//! Input, permissions, focus, and diagnostics fake state.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::input::Hotkey;
use crate::invariant::{InvariantViolation, ensure};
use crate::permissions::{Permission, PermissionState};
use crate::platform::{BatterySnapshot, CapabilityProbe, DiagnosticsSnapshot, FocusSnapshot};

use super::FakeMutation;

type HotkeyCallback = Arc<dyn Fn(Hotkey) + Send + Sync>;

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

    pub(super) fn set_state(&mut self, perm: Permission, state: PermissionState) {
        self.states.insert(perm, state);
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

pub(super) fn focus_snapshot() -> FocusSnapshot {
    FocusSnapshot {
        available: true,
        active: false,
        mode: None,
        name: None,
    }
}
