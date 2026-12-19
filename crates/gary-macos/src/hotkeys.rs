#![allow(unsafe_code)]

//! Native macOS global hotkey event tap (`SessionEventTap`, `KeyDown`).
//!
//! Matches `(keycode, modifiers)` against the active `BTreeSet<Hotkey>` (ignoring non-modifier
//! flags such as Caps Lock, Fn, and Numpad), swallows matched events (`return null`), and invokes
//! the registered callback.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;

use gary_types::{Hotkey, Modifiers};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType,
};

use crate::event_tap::{self, SendRunLoop, TapPort, cgflags_to_modifiers};

/// Callback invoked when an intercepted global hotkey is pressed.
pub type HotkeyCallback = Arc<dyn Fn(Hotkey) + Send + Sync>;

struct TapState {
    index: BTreeMap<(u16, Modifiers), Hotkey>,
    callback: Option<HotkeyCallback>,
    tap_port: TapPort,
}

struct ActiveHotkeyTap {
    state: Arc<Mutex<TapState>>,
    runloop: SendRunLoop,
    thread: Option<JoinHandle<()>>,
}

static HOTKEY_TAP: OnceLock<Mutex<Option<ActiveHotkeyTap>>> = OnceLock::new();

fn build_index(hotkeys: &BTreeSet<Hotkey>) -> BTreeMap<(u16, Modifiers), Hotkey> {
    hotkeys
        .iter()
        .copied()
        .map(|hk| ((hk.key().keycode(), hk.modifiers()), hk))
        .collect()
}

unsafe extern "C-unwind" fn tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event_ptr: NonNull<CGEvent>,
    user_info: *mut c_void,
) -> *mut CGEvent {
    if user_info.is_null() {
        return event_ptr.as_ptr();
    }
    // SAFETY: `user_info` points to the `Arc<Mutex<TapState>>` kept alive until after `CFRunLoop::run()` returns.
    let state_mutex = unsafe { &*(user_info.cast::<Mutex<TapState>>()) };

    if matches!(
        event_type,
        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
    ) {
        if let Ok(st) = state_mutex.lock() {
            st.tap_port.enable();
        }
        return event_ptr.as_ptr();
    }

    if event_type != CGEventType::KeyDown {
        return event_ptr.as_ptr();
    }

    // SAFETY: `event_ptr` is a valid `CGEventRef` owned by the event tap callback.
    let event = unsafe { event_ptr.as_ref() };
    let keycode =
        CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventKeycode) as u16;
    let modifiers = cgflags_to_modifiers(CGEvent::flags(Some(event)));
    let is_autorepeat =
        CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventAutorepeat) != 0;

    let matched = {
        let Ok(st) = state_mutex.lock() else {
            return event_ptr.as_ptr();
        };
        st.index
            .get(&(keycode, modifiers))
            .copied()
            .map(|hk| (hk, st.callback.clone()))
    };

    let Some((hotkey, callback)) = matched else {
        return event_ptr.as_ptr();
    };

    if !is_autorepeat && let Some(cb) = callback {
        drop(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || cb(hotkey),
        )));
    }
    std::ptr::null_mut()
}

fn stop_active(mut active: ActiveHotkeyTap) {
    active.runloop.stop();
    if let Some(th) = active.thread.take() {
        drop(th.join());
    }
}

/// Installs, updates, or tears down the native macOS global hotkey event tap.
pub fn set_global_hotkeys(
    hotkeys: BTreeSet<Hotkey>,
    on_press: Option<HotkeyCallback>,
) -> Result<(), String> {
    let slot = HOTKEY_TAP.get_or_init(|| Mutex::new(None));
    let mut guard = slot
        .lock()
        .map_err(|_| "hotkeys state lock poisoned".to_owned())?;

    if hotkeys.is_empty() {
        if let Some(active) = guard.take() {
            stop_active(active);
        }
        return Ok(());
    }

    let index = build_index(&hotkeys);
    if let Some(ref active) = *guard {
        if let Ok(mut st) = active.state.lock() {
            st.index = index;
            st.callback = on_press;
        }
        return Ok(());
    }

    let state = Arc::new(Mutex::new(TapState {
        index,
        callback: on_press,
        tap_port: TapPort::new(),
    }));
    let mask = 1u64 << CGEventType::KeyDown.0;
    let (runloop, thread) = event_tap::spawn_event_tap(
        "hotkeys",
        event_tap::TapConfig {
            location: CGEventTapLocation::SessionEventTap,
            placement: CGEventTapPlacement::HeadInsertEventTap,
            options: CGEventTapOptions::Default,
            mask,
            create_error: "CGEventTapCreate for global hotkeys failed (Accessibility permission required)",
        },
        tap_callback,
        Arc::clone(&state),
        |st: &mut TapState, port| st.tap_port.set(port),
    )?;
    *guard = Some(ActiveHotkeyTap {
        state,
        runloop,
        thread: Some(thread),
    });
    Ok(())
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use objc2_core_graphics::CGEventFlags;

    use super::*;

    #[test]
    fn cgflags_ignores_non_modifier_flags() {
        let noisy = CGEventFlags::MaskCommand
            | CGEventFlags::MaskShift
            | CGEventFlags::MaskAlphaShift
            | CGEventFlags::MaskSecondaryFn
            | CGEventFlags::MaskNumericPad
            | CGEventFlags::MaskHelp;
        assert_eq!(
            cgflags_to_modifiers(noisy),
            Modifiers::CMD.union(Modifiers::SHIFT)
        );
        assert_eq!(
            cgflags_to_modifiers(CGEventFlags::MaskAlphaShift | CGEventFlags::MaskSecondaryFn),
            Modifiers::NONE
        );
    }

    #[test]
    fn cgflags_maps_hyper_bits_cleanly() {
        let hyper = CGEventFlags::MaskControl
            | CGEventFlags::MaskAlternate
            | CGEventFlags::MaskCommand
            | CGEventFlags::MaskSecondaryFn;
        assert_eq!(cgflags_to_modifiers(hyper), Modifiers::HYPER);
    }

    #[test]
    fn index_matches_keycode_and_exact_modifiers() {
        let cmd_space = Hotkey::parse("cmd+space").expect("parse cmd+space");
        let hyper_ret = Hotkey::parse("hyper+return").expect("parse hyper+return");
        let set: BTreeSet<Hotkey> = [cmd_space, hyper_ret].into_iter().collect();
        let index = build_index(&set);

        assert_eq!(
            index.get(&(cmd_space.key().keycode(), Modifiers::CMD)),
            Some(&cmd_space)
        );
        assert_eq!(
            index.get(&(hyper_ret.key().keycode(), Modifiers::HYPER)),
            Some(&hyper_ret)
        );
        assert_eq!(
            index.get(&(
                cmd_space.key().keycode(),
                Modifiers::CMD.union(Modifiers::SHIFT)
            )),
            None
        );
        assert_eq!(
            index.get(&(cmd_space.key().keycode(), Modifiers::NONE)),
            None
        );
    }
}
