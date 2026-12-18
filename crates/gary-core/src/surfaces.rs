//! M2 `SurfaceManager`: per-(SlotKey, SurfaceName, DisplayId) mount/park/unmount lifecycle.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use gary_types::{
    DisplayId, DisplayInfo, InvariantViolation, Pid, PluginKind, Rect, SlotKey, SurfaceLayer,
    SurfaceName, ensure,
};

use crate::effect::Effect;
use crate::timer::{TimerCommand, TimerId, TimerKind, Token, Tokens};

const PARK_TTL: Duration = Duration::from_secs(60);

/// Key identifying one mounted or parked surface instance on a display.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MountKey {
    pub slot: SlotKey,
    pub surface: SurfaceName,
    pub display: DisplayId,
}

/// Lifecycle phase of a present surface mount (absent = unmounted).
#[derive(Debug, Clone, PartialEq)]
pub enum MountState {
    Mounted {
        layer: SurfaceLayer,
        focusable: bool,
        rect: Rect,
    },
    Parked {
        token: Token,
    },
}

/// M2 state machine managing live/parked overlays, menu click-outside monitoring, and focus return.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceManager {
    own_pid: Pid,
    displays: Vec<DisplayInfo>,
    focused_display: Option<DisplayId>,
    mounts: BTreeMap<MountKey, MountState>,
    focused_mount: Option<MountKey>,
    previous_app: Option<Pid>,
    click_monitor_active: bool,
}

impl SurfaceManager {
    #[must_use]
    pub fn new(own_pid: Pid) -> Self {
        Self {
            own_pid,
            displays: Vec::new(),
            focused_display: None,
            mounts: BTreeMap::new(),
            focused_mount: None,
            previous_app: None,
            click_monitor_active: false,
        }
    }

    /// Updates attached displays (deduplicating display IDs, first wins) and unmounts vanished displays.
    pub fn set_displays(
        &mut self,
        raw: Vec<DisplayInfo>,
        focused: Option<DisplayId>,
    ) -> Vec<Effect> {
        let mut seen = BTreeSet::new();
        let mut deduped = Vec::with_capacity(raw.len());
        for d in raw {
            if seen.insert(d.id.clone()) {
                deduped.push(d);
            }
        }
        self.displays = deduped;
        self.focused_display = focused.filter(|id| seen.contains(id));

        let mut effects = Vec::new();
        let vanished: Vec<MountKey> = self
            .mounts
            .keys()
            .filter(|k| !seen.contains(&k.display))
            .cloned()
            .collect();
        for key in vanished {
            self.unmount_key(&key, true, &mut effects);
        }
        self.sync_click_monitor(&mut effects);
        effects
    }

    /// Mounts (or unparks / updates) a surface on `display`.
    pub fn mount(
        &mut self,
        key: MountKey,
        layer: SurfaceLayer,
        focusable: bool,
        rect: Rect,
    ) -> Vec<Effect> {
        if !self.displays.iter().any(|d| d.id == key.display) {
            return Vec::new();
        }
        let mut effects = Vec::new();
        if let Some(MountState::Parked { token }) = self.mounts.get(&key) {
            effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                kind: TimerKind::SurfacePark {
                    slot: key.slot.clone(),
                    surface: key.surface.clone(),
                    display: key.display.clone(),
                },
                token: *token,
            })));
        }
        self.mounts.insert(
            key.clone(),
            MountState::Mounted {
                layer,
                focusable,
                rect,
            },
        );
        if focusable {
            self.focused_mount = Some(key.clone());
        } else if self.focused_mount.as_ref() == Some(&key) {
            self.transfer_or_restore_focus(&mut effects);
        }
        effects.push(Effect::MountSurface {
            slot: key.slot,
            surface: key.surface,
            display: key.display,
            layer,
            focusable,
            rect,
        });
        self.sync_click_monitor(&mut effects);
        effects
    }

    /// Hides a mounted surface into `Parked` for 60s before final teardown.
    pub fn park(&mut self, key: &MountKey, tokens: &mut Tokens) -> Vec<Effect> {
        let mut effects = Vec::new();
        if !matches!(self.mounts.get(key), Some(MountState::Mounted { .. })) {
            return effects;
        }
        let token = tokens.issue();
        self.mounts
            .insert(key.clone(), MountState::Parked { token });
        if self.focused_mount.as_ref() == Some(key) {
            self.transfer_or_restore_focus(&mut effects);
        }
        effects.push(Effect::ParkSurface {
            slot: key.slot.clone(),
            surface: key.surface.clone(),
            display: key.display.clone(),
        });
        effects.push(Effect::Timer(TimerCommand::Arm {
            id: TimerId {
                kind: TimerKind::SurfacePark {
                    slot: key.slot.clone(),
                    surface: key.surface.clone(),
                    display: key.display.clone(),
                },
                token,
            },
            after: PARK_TTL,
        }));
        self.sync_click_monitor(&mut effects);
        effects
    }

    /// Expires a parked surface if its token matches; stale tokens are ignored.
    /// Does NOT emit a spurious Cancel for the timer that just fired.
    pub fn on_park_expired(&mut self, key: &MountKey, token: Token) -> Vec<Effect> {
        let mut effects = Vec::new();
        if matches!(self.mounts.get(key), Some(MountState::Parked { token: t }) if *t == token) {
            self.unmount_key(key, false, &mut effects);
            self.sync_click_monitor(&mut effects);
        }
        effects
    }

    /// Unmounts every surface for which `keep` returns `false` (e.g. removed from manifest).
    pub fn retain_declared(&mut self, mut keep: impl FnMut(&MountKey) -> bool) -> Vec<Effect> {
        let mut effects = Vec::new();
        let removed: Vec<MountKey> = self.mounts.keys().filter(|k| !keep(k)).cloned().collect();
        for key in removed {
            self.unmount_key(&key, true, &mut effects);
        }
        self.sync_click_monitor(&mut effects);
        effects
    }

    /// Unmounts every surface belonging to `slot` (for example on slot stop or disable).
    pub fn unmount_slot(&mut self, slot: &SlotKey) -> Vec<Effect> {
        let mut effects = Vec::new();
        let keys: Vec<MountKey> = self
            .mounts
            .keys()
            .filter(|k| &k.slot == slot)
            .cloned()
            .collect();
        for key in keys {
            self.unmount_key(&key, true, &mut effects);
        }
        self.sync_click_monitor(&mut effects);
        effects
    }

    /// Unmounts every surface across all slots on shutdown.
    pub fn unmount_all(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        let keys: Vec<MountKey> = self.mounts.keys().cloned().collect();
        for key in keys {
            self.unmount_key(&key, true, &mut effects);
        }
        self.sync_click_monitor(&mut effects);
        effects
    }

    /// Parks all mounted `Menu` surfaces on a click outside.
    pub fn on_click_outside(&mut self, tokens: &mut Tokens) -> Vec<Effect> {
        let menus: Vec<MountKey> = self
            .mounts
            .iter()
            .filter(|(k, v)| {
                k.slot.kind == PluginKind::Menu && matches!(v, MountState::Mounted { .. })
            })
            .map(|(k, _)| k.clone())
            .collect();
        let mut effects = Vec::new();
        for key in menus {
            effects.extend(self.park(&key, tokens));
        }
        effects
    }

    /// Handles an unhandled key; Escape hides `Menu` and `Overlay` surfaces only.
    pub fn on_unhandled_key(
        &mut self,
        key: &MountKey,
        key_name: &str,
        tokens: &mut Tokens,
    ) -> Vec<Effect> {
        if key.slot.kind.hides_on_unhandled_key(key_name) {
            self.park(key, tokens)
        } else {
            Vec::new()
        }
    }

    /// Records the frontmost non-Gary app to restore focus to when all focusable surfaces close.
    pub fn remember_previous_app(&mut self, pid: Pid) {
        if pid != self.own_pid {
            self.previous_app = Some(pid);
        }
    }

    #[must_use]
    pub fn displays(&self) -> &[DisplayInfo] {
        &self.displays
    }

    #[must_use]
    pub fn display_ids(&self) -> BTreeSet<DisplayId> {
        self.displays.iter().map(|d| d.id.clone()).collect()
    }

    #[must_use]
    pub fn focused_display(&self) -> Option<&DisplayId> {
        self.focused_display.as_ref()
    }

    #[must_use]
    pub fn mounts(&self) -> &BTreeMap<MountKey, MountState> {
        &self.mounts
    }

    fn transfer_or_restore_focus(&mut self, effects: &mut Vec<Effect>) {
        let replacement = self
            .mounts
            .iter()
            .find(|(_, v)| {
                matches!(
                    v,
                    MountState::Mounted {
                        focusable: true,
                        ..
                    }
                )
            })
            .map(|(k, _)| k.clone());
        self.focused_mount = replacement;
        if self.focused_mount.is_none()
            && let Some(prev) = self.previous_app.take()
        {
            effects.push(Effect::RestoreAppFocus(prev));
        }
    }

    fn unmount_key(&mut self, key: &MountKey, cancel_timer: bool, effects: &mut Vec<Effect>) {
        if let Some(state) = self.mounts.remove(key) {
            if cancel_timer && let MountState::Parked { token } = state {
                effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                    kind: TimerKind::SurfacePark {
                        slot: key.slot.clone(),
                        surface: key.surface.clone(),
                        display: key.display.clone(),
                    },
                    token,
                })));
            }
            if self.focused_mount.as_ref() == Some(key) {
                self.transfer_or_restore_focus(effects);
            }
            effects.push(Effect::UnmountSurface {
                slot: key.slot.clone(),
                surface: key.surface.clone(),
                display: key.display.clone(),
            });
        }
    }

    fn sync_click_monitor(&mut self, effects: &mut Vec<Effect>) {
        let should_be_active = self.mounts.iter().any(|(k, v)| {
            k.slot.kind == PluginKind::Menu && matches!(v, MountState::Mounted { .. })
        });
        if should_be_active != self.click_monitor_active {
            self.click_monitor_active = should_be_active;
            effects.push(Effect::SetClickOutsideMonitor(should_be_active));
        }
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let mut display_ids = BTreeSet::new();
        for d in &self.displays {
            ensure(display_ids.insert(&d.id), "SurfaceManager", || {
                format!("duplicate display id {}", d.id)
            })?;
        }
        if let Some(ref fd) = self.focused_display {
            ensure(display_ids.contains(fd), "SurfaceManager", || {
                format!("focused_display {fd} is not in displays")
            })?;
        }
        for key in self.mounts.keys() {
            ensure(display_ids.contains(&key.display), "SurfaceManager", || {
                format!("mount on unknown display {}", key.display)
            })?;
        }
        let any_menu_mounted = self.mounts.iter().any(|(k, v)| {
            k.slot.kind == PluginKind::Menu && matches!(v, MountState::Mounted { .. })
        });
        ensure(
            self.click_monitor_active == any_menu_mounted,
            "SurfaceManager",
            || "click_monitor_active disagrees with mounted menus".into(),
        )?;
        ensure(
            self.previous_app != Some(self.own_pid),
            "SurfaceManager",
            || "previous_app equals own_pid".into(),
        )?;
        if let Some(ref fm) = self.focused_mount {
            ensure(
                matches!(
                    self.mounts.get(fm),
                    Some(MountState::Mounted {
                        focusable: true,
                        ..
                    })
                ),
                "SurfaceManager",
                || "focused_mount is not a mounted focusable surface".into(),
            )?;
        }
        Ok(())
    }
}
