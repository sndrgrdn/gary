//! M2 `SurfaceManager`: per-(SlotKey, SurfaceName, DisplayId) mount/park/unmount lifecycle.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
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
    mounts: BTreeMap<Arc<MountKey>, MountState>,
    focused_mount: Option<Arc<MountKey>>,
    previous_app: Option<Pid>,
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
        }
    }

    /// Updates attached displays (deduplicating display IDs, first wins) and unmounts vanished displays.
    pub fn set_displays(
        &mut self,
        raw: Vec<DisplayInfo>,
        focused: Option<DisplayId>,
        effects: &mut Vec<Effect>,
    ) {
        let mut seen = BTreeSet::new();
        let mut deduped = Vec::with_capacity(raw.len());
        for d in raw {
            if seen.insert(d.id.clone()) {
                deduped.push(d);
            }
        }
        self.displays = deduped;
        self.focused_display = focused.filter(|id| seen.contains(id));

        let was = self.has_mounted_menu();
        let vanished: Vec<Arc<MountKey>> = self
            .mounts
            .keys()
            .filter(|k| !seen.contains(&k.display))
            .cloned()
            .collect();
        for key in vanished {
            self.unmount_key(key.as_ref(), true, effects);
        }
        self.sync_click_monitor(was, effects);
    }

    /// Mounts (or unparks / updates) a surface on `display`; rejects invalid rectangles.
    pub fn mount(
        &mut self,
        key: MountKey,
        layer: SurfaceLayer,
        focusable: bool,
        rect: Rect,
        effects: &mut Vec<Effect>,
    ) {
        if !rect.is_valid() || !self.displays.iter().any(|d| d.id == key.display) {
            return;
        }
        let key = Arc::new(key);
        let was = self.has_mounted_menu();
        let parked = match self.mounts.get(key.as_ref()) {
            Some(MountState::Parked { token }) => Some(*token),
            Some(MountState::Mounted { .. }) | None => None,
        };
        if let Some(token) = parked {
            effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                kind: TimerKind::SurfacePark {
                    slot: key.slot.clone(),
                    surface: key.surface.clone(),
                    display: key.display.clone(),
                },
                token,
            })));
        }
        self.mounts.insert(
            Arc::clone(&key),
            MountState::Mounted {
                layer,
                focusable,
                rect,
            },
        );
        if focusable {
            self.focused_mount = Some(Arc::clone(&key));
        } else if self.focused_mount.as_deref() == Some(key.as_ref()) {
            self.transfer_or_restore_focus(effects);
        }
        effects.push(Effect::MountSurface {
            slot: key.slot.clone(),
            surface: key.surface.clone(),
            display: key.display.clone(),
            layer,
            focusable,
            rect,
        });
        self.sync_click_monitor(was, effects);
    }

    /// Hides a mounted surface into `Parked` for 60s before final teardown.
    pub fn park(&mut self, key: &MountKey, tokens: &mut Tokens, effects: &mut Vec<Effect>) {
        let stored_key = match self.mounts.get_key_value(key) {
            Some((stored, MountState::Mounted { .. })) => Arc::clone(stored),
            Some((_, MountState::Parked { .. })) | None => return,
        };
        let Some(token) = tokens.issue() else {
            return;
        };
        let was = self.has_mounted_menu();
        self.mounts
            .insert(Arc::clone(&stored_key), MountState::Parked { token });
        if self.focused_mount.as_deref() == Some(key) {
            self.transfer_or_restore_focus(effects);
        }
        effects.push(Effect::ParkSurface {
            slot: stored_key.slot.clone(),
            surface: stored_key.surface.clone(),
            display: stored_key.display.clone(),
        });
        effects.push(Effect::Timer(TimerCommand::Arm {
            id: TimerId {
                kind: TimerKind::SurfacePark {
                    slot: stored_key.slot.clone(),
                    surface: stored_key.surface.clone(),
                    display: stored_key.display.clone(),
                },
                token,
            },
            after: PARK_TTL,
        }));
        self.sync_click_monitor(was, effects);
    }

    /// Expires a parked surface if its token matches; stale tokens are ignored.
    /// Does NOT emit a spurious Cancel for the timer that just fired.
    pub fn on_park_expired(&mut self, key: &MountKey, token: Token, effects: &mut Vec<Effect>) {
        if !matches!(
            self.mounts.get(key),
            Some(MountState::Parked { token: current }) if *current == token
        ) {
            return;
        }
        let was = self.has_mounted_menu();
        self.unmount_key(key, false, effects);
        self.sync_click_monitor(was, effects);
    }

    /// Unmounts every surface for which `keep` returns `false` (e.g. removed from manifest).
    pub fn retain_declared(
        &mut self,
        mut keep: impl FnMut(&MountKey) -> bool,
        effects: &mut Vec<Effect>,
    ) {
        let removed: Vec<Arc<MountKey>> = self
            .mounts
            .keys()
            .filter(|key| !keep(key.as_ref()))
            .cloned()
            .collect();
        let was = self.has_mounted_menu();
        for key in removed {
            self.unmount_key(key.as_ref(), true, effects);
        }
        self.sync_click_monitor(was, effects);
    }

    /// Unmounts every surface belonging to `slot` (for example on slot stop or disable).
    pub fn unmount_slot(&mut self, slot: &SlotKey, effects: &mut Vec<Effect>) {
        self.retain_declared(|key| &key.slot != slot, effects);
    }

    /// Unmounts every surface across all slots on shutdown.
    pub fn unmount_all(&mut self, effects: &mut Vec<Effect>) {
        self.retain_declared(|_| false, effects);
    }

    /// Parks all mounted `Menu` surfaces on a click outside.
    pub fn on_click_outside(&mut self, tokens: &mut Tokens, effects: &mut Vec<Effect>) {
        let menus: Vec<Arc<MountKey>> = self
            .mounts
            .iter()
            .filter(|(key, state)| {
                key.slot.kind == PluginKind::Menu && matches!(state, MountState::Mounted { .. })
            })
            .map(|(key, _)| Arc::clone(key))
            .collect();
        for key in menus {
            self.park(key.as_ref(), tokens, effects);
        }
    }

    /// Handles an unhandled key; Escape hides `Menu` and `Overlay` surfaces only.
    pub fn on_unhandled_key(
        &mut self,
        key: &MountKey,
        key_name: &str,
        tokens: &mut Tokens,
        effects: &mut Vec<Effect>,
    ) {
        if key.slot.kind.hides_on_unhandled_key(key_name) {
            self.park(key, tokens, effects);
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
    pub fn mounts(&self) -> &BTreeMap<Arc<MountKey>, MountState> {
        &self.mounts
    }

    #[must_use]
    pub fn has_mounted_menu(&self) -> bool {
        self.mounts.iter().any(|(key, state)| {
            key.slot.kind == PluginKind::Menu && matches!(state, MountState::Mounted { .. })
        })
    }

    fn transfer_or_restore_focus(&mut self, effects: &mut Vec<Effect>) {
        let replacement = self
            .mounts
            .iter()
            .find(|(_, state)| {
                matches!(
                    state,
                    MountState::Mounted {
                        focusable: true,
                        ..
                    }
                )
            })
            .map(|(key, _)| Arc::clone(key));
        self.focused_mount = replacement;
        if self.focused_mount.is_none()
            && let Some(prev) = self.previous_app.take()
        {
            effects.push(Effect::RestoreAppFocus(prev));
        }
    }

    fn unmount_key(&mut self, key: &MountKey, cancel_timer: bool, effects: &mut Vec<Effect>) {
        let Some(state) = self.mounts.remove(key) else {
            return;
        };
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
        if self.focused_mount.as_deref() == Some(key) {
            self.transfer_or_restore_focus(effects);
        }
        effects.push(Effect::UnmountSurface {
            slot: key.slot.clone(),
            surface: key.surface.clone(),
            display: key.display.clone(),
        });
    }

    fn sync_click_monitor(&mut self, was: bool, effects: &mut Vec<Effect>) {
        let is = self.has_mounted_menu();
        if was != is {
            effects.push(Effect::SetClickOutsideMonitor(is));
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
        for (key, state) in &self.mounts {
            ensure(display_ids.contains(&key.display), "SurfaceManager", || {
                format!("mount on unknown display {}", key.display)
            })?;
            if let MountState::Mounted { rect, .. } = state {
                ensure(rect.is_valid(), "SurfaceManager", || {
                    format!("mount for {} has invalid rect {rect:?}", key.slot)
                })?;
            }
        }
        ensure(
            self.previous_app != Some(self.own_pid),
            "SurfaceManager",
            || "previous_app equals own_pid".into(),
        )?;
        if let Some(ref fm) = self.focused_mount {
            ensure(
                matches!(
                    self.mounts.get(fm.as_ref()),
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
