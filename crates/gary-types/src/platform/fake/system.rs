//! Clipboard, input, permissions, apps, focus, diagnostics, and system fake state.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::input::Hotkey;
use crate::invariant::{InvariantViolation, ensure};
use crate::permissions::{Permission, PermissionState};
use crate::platform::{
    AppInfo, AppsSnapshot, BatterySnapshot, CapabilityProbe, ClipboardSnapshot,
    DiagnosticsSnapshot, FocusSnapshot, SystemSnapshot,
};

use super::FakeMutation;

type HotkeyCallback = Arc<dyn Fn(Hotkey) + Send + Sync>;

#[derive(Default)]
pub(super) struct ClipboardState {
    pub(super) text: Option<String>,
    count: isize,
}

impl ClipboardState {
    pub(super) fn snapshot(&self) -> ClipboardSnapshot {
        ClipboardSnapshot {
            count: self.count,
            has_text: self.text.is_some(),
            ..ClipboardSnapshot::default()
        }
    }

    pub(super) fn write_text(&mut self, text: &str) -> FakeMutation {
        self.text = Some(text.to_owned());
        self.count = self.count.saturating_add(1);
        FakeMutation::WriteClipboard(text.to_owned())
    }

    pub(super) fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(self.count >= 0, "FakePlatform", || {
            format!("negative clipboard count {}", self.count)
        })
    }
}

#[derive(Default)]
pub(super) struct InputState {
    pub(super) global_hotkeys: BTreeSet<Hotkey>,
    global_hotkey_callback: Option<HotkeyCallback>,
}

impl InputState {
    pub(super) fn set_global_hotkeys(
        &mut self,
        hotkeys: BTreeSet<Hotkey>,
        on_press: Option<HotkeyCallback>,
    ) -> FakeMutation {
        self.global_hotkeys = hotkeys.clone();
        self.global_hotkey_callback = if hotkeys.is_empty() { None } else { on_press };
        FakeMutation::SetGlobalHotkeys(hotkeys)
    }

    pub(super) fn callback_for(&self, hotkey: &Hotkey) -> Option<HotkeyCallback> {
        if self.global_hotkeys.contains(hotkey) {
            self.global_hotkey_callback.clone()
        } else {
            None
        }
    }

    pub(super) fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.global_hotkey_callback.is_none() || !self.global_hotkeys.is_empty(),
            "FakePlatform",
            || "global hotkey callback present with empty hotkey set".to_owned(),
        )
    }
}

pub(super) struct PermissionsState {
    states: BTreeMap<Permission, PermissionState>,
}

impl Default for PermissionsState {
    fn default() -> Self {
        let mut states = BTreeMap::new();
        for p in Permission::ALL {
            states.insert(p, PermissionState::NotDetermined);
        }
        Self { states }
    }
}

impl PermissionsState {
    pub(super) fn check(&self, perm: Permission) -> PermissionState {
        self.states
            .get(&perm)
            .copied()
            .unwrap_or(PermissionState::NotDetermined)
    }

    pub(super) fn request(&mut self, perm: Permission) -> (PermissionState, FakeMutation) {
        self.states.insert(perm, PermissionState::Granted);
        (
            PermissionState::Granted,
            FakeMutation::RequestPermission(perm),
        )
    }

    pub(super) fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.states.len() == Permission::ALL.len()
                && Permission::ALL
                    .iter()
                    .all(|perm| self.states.contains_key(perm)),
            "FakePlatform",
            || "permissions map does not cover Permission::ALL".into(),
        )
    }
}

pub(super) fn default_battery() -> BatterySnapshot {
    BatterySnapshot {
        present: true,
        percent: Some(88.0),
        charging: false,
        source: "battery".to_owned(),
    }
}

pub(super) fn check_battery_invariants(
    battery: &BatterySnapshot,
) -> Result<(), InvariantViolation> {
    if let Some(percent) = battery.percent {
        ensure(
            percent.is_finite() && (0.0..=100.0).contains(&percent),
            "FakePlatform",
            || format!("battery percent {percent} out of range 0..=100"),
        )?;
    }
    Ok(())
}

pub(super) fn system_snapshot() -> SystemSnapshot {
    SystemSnapshot {
        load_1m: 0.5,
        load_5m: 0.4,
        load_15m: 0.3,
        cpu_count: 8,
    }
}

pub(super) fn diagnostics(display_count: usize) -> DiagnosticsSnapshot {
    DiagnosticsSnapshot {
        features: vec![CapabilityProbe {
            feature: "fake-platform".to_owned(),
            available: true,
        }],
        symbols_available: true,
        display_count,
    }
}

pub(super) fn apps_snapshot() -> AppsSnapshot {
    let finder = AppInfo {
        app: Some("com.apple.finder".to_owned()),
        name: "Finder".to_owned(),
        pid: 500,
        path: Some("/System/Library/CoreServices/Finder.app".to_owned()),
        active: true,
        hidden: false,
    };
    AppsSnapshot {
        frontmost: Some(finder.clone()),
        running: vec![finder],
    }
}

pub(super) fn fake_app(app: &str) -> AppInfo {
    AppInfo {
        app: Some(app.to_owned()),
        name: app.to_owned(),
        pid: 700,
        path: None,
        active: true,
        hidden: false,
    }
}

pub(super) fn focus_snapshot() -> FocusSnapshot {
    FocusSnapshot {
        available: true,
        active: false,
        mode: None,
        name: None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use super::{InputState, check_battery_invariants, default_battery};
    use crate::input::{Hotkey, KeyName, Modifiers};
    use crate::platform::BatterySnapshot;

    #[test]
    fn input_state_invariants_require_hotkeys_when_callback_is_present() {
        let mut input = InputState::default();
        assert!(input.check_invariants().is_ok());

        input.global_hotkey_callback = Some(Arc::new(|_| {}));
        assert!(input.check_invariants().is_err());

        let hk = Hotkey::new(Modifiers::CMD, KeyName::parse("k").expect("key")).expect("hotkey");
        let mut set = BTreeSet::new();
        set.insert(hk);
        let _ = input.set_global_hotkeys(set, Some(Arc::new(|_| {})));
        assert!(input.check_invariants().is_ok());

        let _ = input.set_global_hotkeys(BTreeSet::new(), Some(Arc::new(|_| {})));
        assert!(input.check_invariants().is_ok());
    }

    #[test]
    fn battery_invariants_accept_unit_percent_and_reject_invalid_values() {
        assert!(check_battery_invariants(&default_battery()).is_ok());
        for valid in [None, Some(0.0), Some(50.0), Some(100.0)] {
            let snap = BatterySnapshot {
                percent: valid,
                ..default_battery()
            };
            assert!(check_battery_invariants(&snap).is_ok());
        }
        for invalid in [
            Some(-0.01),
            Some(100.01),
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(f64::NEG_INFINITY),
        ] {
            let snap = BatterySnapshot {
                percent: invalid,
                ..default_battery()
            };
            assert!(check_battery_invariants(&snap).is_err());
        }
    }
}
