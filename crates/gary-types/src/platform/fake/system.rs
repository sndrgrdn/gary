//! Clipboard, input, permissions, apps, calendar, focus, diagnostics, and system fake state.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::input::Hotkey;
use crate::invariant::{InvariantViolation, ensure};
use crate::permissions::{Permission, PermissionState};
use crate::platform::{
    AppInfo, AppsSnapshot, BatterySnapshot, CalendarEvent, CalendarInfo, CalendarSnapshot,
    CapabilityProbe, ClipboardSnapshot, DiagnosticsSnapshot, FocusSnapshot, InstalledApp,
    PasteResult, SystemSnapshot,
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

    pub(super) fn write_image(&mut self, path: &Path) -> (isize, FakeMutation) {
        self.count = self.count.saturating_add(1);
        (
            self.count,
            FakeMutation::WriteClipboardImage(path.display().to_string()),
        )
    }

    pub(super) fn write_files(&mut self, paths: &[PathBuf]) -> (isize, FakeMutation) {
        self.count = self.count.saturating_add(1);
        let list = paths.iter().map(|p| p.display().to_string()).collect();
        (self.count, FakeMutation::WriteClipboardFiles(list))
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
}

pub(super) struct PermissionsState {
    states: BTreeMap<Permission, PermissionState>,
    auto_grant_on_request: bool,
}

impl Default for PermissionsState {
    fn default() -> Self {
        let mut states = BTreeMap::new();
        for p in Permission::ALL {
            states.insert(p, PermissionState::NotDetermined);
        }
        Self {
            states,
            auto_grant_on_request: true,
        }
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
        let state = if self.auto_grant_on_request {
            self.states.insert(perm, PermissionState::Granted);
            PermissionState::Granted
        } else {
            self.states
                .get(&perm)
                .copied()
                .unwrap_or(PermissionState::Denied)
        };
        (state, FakeMutation::RequestPermission(perm))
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
        vision_available: true,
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

pub(super) fn installed_apps() -> Vec<InstalledApp> {
    vec![InstalledApp {
        name: "Finder".to_owned(),
        path: "/System/Library/CoreServices/Finder.app".to_owned(),
        app: Some("com.apple.finder".to_owned()),
    }]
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

pub(super) fn paste_result() -> PasteResult {
    PasteResult {
        app: Some("com.apple.finder".to_owned()),
        name: Some("Finder".to_owned()),
    }
}

pub(super) fn calendar_snapshot() -> CalendarSnapshot {
    CalendarSnapshot {
        available: true,
        reason: None,
        count: 1,
    }
}

pub(super) fn calendar_list() -> Result<Vec<CalendarInfo>, String> {
    Ok(vec![CalendarInfo {
        id: "fake-cal".to_owned(),
        title: "Work".to_owned(),
        color: "#3b82f6".to_owned(),
        source: "Local".to_owned(),
    }])
}

pub(super) fn calendar_events(start_ms: i64, end_ms: i64) -> Result<Vec<CalendarEvent>, String> {
    if end_ms < start_ms {
        return Ok(Vec::new());
    }
    Ok(vec![CalendarEvent {
        id: "evt-1".to_owned(),
        calendar: "fake-cal".to_owned(),
        title: "Standup".to_owned(),
        start_ms,
        end_ms: start_ms.saturating_add(1_800_000).min(end_ms),
        all_day: false,
        location: None,
        color: "#3b82f6".to_owned(),
    }])
}
