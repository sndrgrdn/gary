#![allow(unsafe_code)]

//! System power actions (sleep, lock, restart, shutdown, logout, stay-awake assertions)
//! and Cmd+V paste synthesis.

use std::process::Command;
use std::sync::Mutex;

use gary_types::{AwakeMode, PasteResult, PowerAction};
use objc2_core_foundation::CFString;
use objc2_core_graphics::{
    CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
};

use crate::spi;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AwakeAssertion {
    Off,
    System(u32),
    Display(u32),
}

impl AwakeAssertion {
    const fn mode(self) -> AwakeMode {
        match self {
            Self::Off => AwakeMode::Off,
            Self::System(_) => AwakeMode::System,
            Self::Display(_) => AwakeMode::Display,
        }
    }

    const fn id(self) -> Option<u32> {
        match self {
            Self::Off => None,
            Self::System(id) | Self::Display(id) => Some(id),
        }
    }
}

static AWAKE_ASSERTION: Mutex<AwakeAssertion> = Mutex::new(AwakeAssertion::Off);

const K_VK_ANSI_V: u16 = 9;
const K_VK_ANSI_Q: u16 = 12;

/// Returns the currently active sleep-prevention assertion mode.
#[must_use]
pub fn stay_awake_mode() -> AwakeMode {
    AWAKE_ASSERTION
        .lock()
        .map(|g| g.mode())
        .unwrap_or(AwakeMode::Off)
}

fn apply_stay_awake(
    slot: &mut AwakeAssertion,
    mode: AwakeMode,
    release: impl FnOnce(u32),
    create: impl FnOnce(&str) -> Result<u32, String>,
) -> Result<(), String> {
    if let Some(prev) = std::mem::replace(slot, AwakeAssertion::Off).id() {
        release(prev);
    }
    let (assertion_type, make_state): (&str, fn(u32) -> AwakeAssertion) = match mode {
        AwakeMode::Off => return Ok(()),
        AwakeMode::System => ("PreventUserIdleSystemSleep", AwakeAssertion::System),
        AwakeMode::Display => ("PreventUserIdleDisplaySleep", AwakeAssertion::Display),
    };
    let id = create(assertion_type)?;
    *slot = make_state(id);
    Ok(())
}

/// Holds or releases an IOKit sleep-prevention assertion.
pub fn set_stay_awake(mode: AwakeMode) -> Result<(), String> {
    let mut guard = AWAKE_ASSERTION
        .lock()
        .map_err(|_| "awake assertion lock poisoned".to_owned())?;
    apply_stay_awake(
        &mut guard,
        mode,
        |prev| {
            if let Some(release) = spi::table().iopm_assert_release {
                // SAFETY: Releases a previously acquired `IOPMAssertionID`.
                let _ = unsafe { release(prev) };
            }
        },
        |assertion_type| {
            let Some(create) = spi::table().iopm_assert_create else {
                return Err("IOPMAssertionCreateWithName unavailable".to_owned());
            };
            let cf_type = CFString::from_str(assertion_type);
            let cf_name = CFString::from_str("Gary stayAwake");
            let mut id: u32 = 0;
            let t_ptr: *const CFString = &*cf_type;
            let n_ptr: *const CFString = &*cf_name;
            // SAFETY: Passes valid `CFStringRef`s and aligned out-pointer `id`.
            let status = unsafe { create(t_ptr.cast(), 255, n_ptr.cast(), &raw mut id) };
            if status != 0 {
                return Err(format!("IOPMAssertionCreateWithName failed ({status})"));
            }
            Ok(id)
        },
    )
}

/// Executes a system power lifecycle action.
pub fn power_action(action: PowerAction) -> Result<(), String> {
    match action {
        PowerAction::Sleep => sleep_now(),
        PowerAction::Lock => lock_screen(),
        PowerAction::Restart => loginwindow_event("restart"),
        PowerAction::ShutDown => loginwindow_event("shut down"),
        PowerAction::LogOut => loginwindow_event("log out"),
    }
}

fn sleep_now() -> Result<(), String> {
    let t = spi::table();
    let (Some(find), Some(sleep), Some(close)) = (t.iopm_find, t.iopm_sleep, t.io_close) else {
        return Err("IOKit power management symbols unavailable".to_owned());
    };
    // SAFETY: Opens root power management port, requests sleep, and closes port immediately.
    let status = unsafe {
        let port = find(0);
        if port == 0 {
            return Err("IOPMFindPowerManagement returned null port".to_owned());
        }
        let res = sleep(port);
        let _ = close(port);
        res
    };
    if status == 0 {
        Ok(())
    } else {
        Err(format!("IOPMSleepSystem refused ({status})"))
    }
}

fn lock_screen() -> Result<(), String> {
    if !spi::cg_preflight_post_event() {
        return Err("Accessibility permission required for power.lock".to_owned());
    }
    let src = CGEventSource::new(CGEventSourceStateID::HIDSystemState);
    let flags = CGEventFlags::MaskControl | CGEventFlags::MaskCommand;
    for down in [true, false] {
        let Some(ev) = CGEvent::new_keyboard_event(src.as_deref(), K_VK_ANSI_Q, down) else {
            return Err("failed to synthesize lock key event".to_owned());
        };
        CGEvent::set_flags(Some(&ev), flags);
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&ev));
    }
    Ok(())
}

fn loginwindow_event(verb: &str) -> Result<(), String> {
    let script = format!("tell application \"System Events\" to {verb}");
    let status = Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(&script)
        .status()
        .map_err(|e| format!("failed to invoke osascript: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("System Events refused {verb} ({status})"))
    }
}

/// Synthesizes Cmd+V into the currently frontmost application.
pub fn paste_into_frontmost() -> Result<PasteResult, String> {
    if !spi::cg_preflight_post_event() {
        return Err("Accessibility permission required for paste".to_owned());
    }
    let front = crate::apps::apps_snapshot().frontmost;
    let src = CGEventSource::new(CGEventSourceStateID::CombinedSessionState);
    for down in [true, false] {
        let Some(ev) = CGEvent::new_keyboard_event(src.as_deref(), K_VK_ANSI_V, down) else {
            return Err("failed to synthesize paste key event".to_owned());
        };
        CGEvent::set_flags(Some(&ev), CGEventFlags::MaskCommand);
        CGEvent::post(CGEventTapLocation::SessionEventTap, Some(&ev));
    }
    Ok(PasteResult {
        app: front.as_ref().and_then(|f| f.app.clone()),
        name: front.map(|f| f.name),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stay_awake_mode_defaults_to_off() {
        assert_eq!(stay_awake_mode(), AwakeMode::Off);
    }

    #[test]
    fn apply_stay_awake_transitions_track_mode_and_release_previous() {
        let mut slot = AwakeAssertion::Off;
        let mut released = Vec::new();
        let mut created = Vec::new();

        apply_stay_awake(
            &mut slot,
            AwakeMode::Off,
            |id| released.push(id),
            |kind| {
                created.push(kind.to_owned());
                Ok(1)
            },
        )
        .expect("off->off ok");
        assert_eq!(slot.mode(), AwakeMode::Off);
        assert!(released.is_empty());
        assert!(created.is_empty());

        apply_stay_awake(
            &mut slot,
            AwakeMode::System,
            |id| released.push(id),
            |kind| {
                created.push(kind.to_owned());
                Ok(41)
            },
        )
        .expect("off->system ok");
        assert_eq!(slot, AwakeAssertion::System(41));
        assert_eq!(slot.mode(), AwakeMode::System);
        assert!(released.is_empty());
        assert_eq!(created, vec!["PreventUserIdleSystemSleep"]);

        apply_stay_awake(
            &mut slot,
            AwakeMode::Display,
            |id| released.push(id),
            |kind| {
                created.push(kind.to_owned());
                Ok(42)
            },
        )
        .expect("system->display ok");
        assert_eq!(slot, AwakeAssertion::Display(42));
        assert_eq!(slot.mode(), AwakeMode::Display);
        assert_eq!(released, vec![41]);
        assert_eq!(
            created,
            vec!["PreventUserIdleSystemSleep", "PreventUserIdleDisplaySleep"]
        );

        apply_stay_awake(
            &mut slot,
            AwakeMode::Off,
            |id| released.push(id),
            |_| Err("should not create when turning off".to_owned()),
        )
        .expect("display->off ok");
        assert_eq!(slot, AwakeAssertion::Off);
        assert_eq!(slot.mode(), AwakeMode::Off);
        assert_eq!(released, vec![41, 42]);
    }

    #[test]
    fn apply_stay_awake_create_failure_resets_mode_to_off_after_release() {
        let mut slot = AwakeAssertion::System(99);
        let mut released = Vec::new();

        let err = apply_stay_awake(
            &mut slot,
            AwakeMode::Display,
            |id| released.push(id),
            |_| Err("create failed".to_owned()),
        );
        assert!(err.is_err());
        assert_eq!(released, vec![99]);
        assert_eq!(slot, AwakeAssertion::Off);
        assert_eq!(slot.mode(), AwakeMode::Off);
    }
}
