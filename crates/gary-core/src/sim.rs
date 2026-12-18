//! Deterministic simulated macOS host (`sim` feature) for executing `gary-core` [`Effect`]s in tests.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use gary_protocol::{ProcessExit, Response};
use gary_types::{
    DisplayId, Instant, Rect, Rgba, SlotKey, SurfaceLayer, SurfaceName, Topic, WallTime,
};

use crate::effect::Effect;
use crate::event::{Event, Input};
use crate::shell::Shell;
use crate::timer::{RequestId, TimerCommand, TimerId, VmId};

/// In-memory deterministic macOS simulation that executes [`Shell`] effects and manages virtual time.
#[derive(Debug, Clone)]
pub struct SimHost {
    pub now: Instant,
    pub wall: WallTime,
    pub armed_timers: BTreeMap<TimerId, Instant>,
    pub running_vms: BTreeMap<SlotKey, BTreeSet<VmId>>,
    pub mounted_surfaces: BTreeMap<(SlotKey, SurfaceName, DisplayId), (SurfaceLayer, bool, Rect)>,
    pub parked_surfaces: BTreeSet<(SlotKey, SurfaceName, DisplayId)>,
    pub running_feeds: BTreeSet<Topic>,
    pub delivered_topics: Vec<(SlotKey, Topic, serde_json::Value)>,
    pub menubar_hidden: bool,
    pub dock_reserve: Option<(String, f64)>,
    pub restore_persisted: bool,
    pub bar_levels: BTreeMap<DisplayId, (isize, f64)>,
    pub bar_contrast: BTreeMap<DisplayId, Option<Rgba>>,
    pub click_monitor_active: bool,
    pub ipc_replies: BTreeMap<RequestId, Response>,
    pub exited: Option<ProcessExit>,
}

impl Default for SimHost {
    fn default() -> Self {
        Self::new()
    }
}

impl SimHost {
    #[must_use]
    pub fn new() -> Self {
        Self {
            now: Instant::from_millis(1_000),
            wall: WallTime::from_micros(1_700_000_000_000_000),
            armed_timers: BTreeMap::new(),
            running_vms: BTreeMap::new(),
            mounted_surfaces: BTreeMap::new(),
            parked_surfaces: BTreeSet::new(),
            running_feeds: BTreeSet::new(),
            delivered_topics: Vec::new(),
            menubar_hidden: false,
            dock_reserve: None,
            restore_persisted: false,
            bar_levels: BTreeMap::new(),
            bar_contrast: BTreeMap::new(),
            click_monitor_active: false,
            ipc_replies: BTreeMap::new(),
            exited: None,
        }
    }

    /// Drives one [`Event`] through `shell` and applies every resulting [`Effect`] to the sim host.
    pub fn drive(&mut self, shell: &mut Shell, event: Event) -> Vec<Effect> {
        if let Event::VmFailed { ref slot, vm, .. } = event
            && let Some(set) = self.running_vms.get_mut(slot)
        {
            set.remove(&vm);
            if set.is_empty() {
                self.running_vms.remove(slot);
            }
        }
        let effects = shell.step(Input {
            now: self.now,
            wall: self.wall,
            event,
        });
        self.apply_effects(&effects);
        effects
    }

    /// Advances virtual time by `delta`, firing due timers in deterministic order (bounded at
    /// 4,096 timer firings per call so periodic timers + `Duration::MAX` never hang).
    pub fn advance(&mut self, shell: &mut Shell, delta: Duration) -> Vec<Effect> {
        self.advance_bounded(shell, delta, 4_096)
    }

    /// Advances virtual time by `delta`, firing at most `max_fires` timers.
    pub fn advance_bounded(
        &mut self,
        shell: &mut Shell,
        delta: Duration,
        max_fires: usize,
    ) -> Vec<Effect> {
        let target = self.now.saturating_add(delta);
        let mut all = Vec::new();
        for _ in 0..max_fires {
            let next_due = self
                .armed_timers
                .iter()
                .filter(|(_, deadline)| **deadline <= target)
                .min_by(|(id_a, t_a), (id_b, t_b)| t_a.cmp(t_b).then_with(|| id_a.cmp(id_b)))
                .map(|(id, t)| (id.clone(), *t));
            let Some((timer_id, deadline)) = next_due else {
                break;
            };
            let step = deadline.saturating_since(self.now);
            self.armed_timers.remove(&timer_id);
            self.now = deadline;
            self.wall = self.wall.saturating_add(step);
            all.extend(self.drive(shell, Event::Timer(timer_id)));
        }
        let rem = target.saturating_since(self.now);
        self.now = target;
        self.wall = self.wall.saturating_add(rem);
        all
    }

    pub fn apply_effects(&mut self, effects: &[Effect]) {
        for effect in effects {
            match effect {
                Effect::Timer(TimerCommand::Arm { id, after }) => {
                    self.armed_timers
                        .insert(id.clone(), self.now.saturating_add(*after));
                }
                Effect::Timer(TimerCommand::Cancel(id)) => {
                    self.armed_timers.remove(id);
                }
                Effect::StartVm { slot, vm, .. } => {
                    self.running_vms
                        .entry(slot.clone())
                        .or_default()
                        .insert(*vm);
                }
                Effect::StopVm { slot, vm } => {
                    if let Some(set) = self.running_vms.get_mut(slot) {
                        set.remove(vm);
                        if set.is_empty() {
                            self.running_vms.remove(slot);
                        }
                    }
                }
                Effect::MountSurface {
                    slot,
                    surface,
                    display,
                    layer,
                    focusable,
                    rect,
                } => {
                    let key = (slot.clone(), surface.clone(), display.clone());
                    self.parked_surfaces.remove(&key);
                    self.mounted_surfaces
                        .insert(key, (*layer, *focusable, *rect));
                }
                Effect::ParkSurface {
                    slot,
                    surface,
                    display,
                } => {
                    let key = (slot.clone(), surface.clone(), display.clone());
                    self.mounted_surfaces.remove(&key);
                    self.parked_surfaces.insert(key);
                }
                Effect::UnmountSurface {
                    slot,
                    surface,
                    display,
                } => {
                    let key = (slot.clone(), surface.clone(), display.clone());
                    self.mounted_surfaces.remove(&key);
                    self.parked_surfaces.remove(&key);
                }
                Effect::SetClickOutsideMonitor(active) => {
                    self.click_monitor_active = *active;
                }
                Effect::SetBarContrastForeground { display, color } => {
                    self.bar_contrast.insert(display.clone(), *color);
                }
                Effect::SetBarOverlayReveal {
                    display,
                    level,
                    opacity,
                } => {
                    self.bar_levels.insert(display.clone(), (*level, *opacity));
                }
                Effect::StartTopicFeed(topic) => {
                    self.running_feeds.insert(topic.clone());
                }
                Effect::StopTopicFeed(topic) => {
                    self.running_feeds.remove(topic);
                }
                Effect::DeliverTopic { slot, topic, value } => {
                    self.delivered_topics
                        .push((slot.clone(), topic.clone(), value.clone()));
                }
                Effect::ApplyMenuBarHidden(hidden) => {
                    self.menubar_hidden = *hidden;
                }
                Effect::ApplyDockReserve(reserve) => {
                    self.dock_reserve = reserve.clone();
                }
                Effect::PersistSystemRestore(persisted) => {
                    self.restore_persisted = *persisted;
                }
                Effect::IpcReply { id, response } => {
                    self.ipc_replies.insert(*id, response.clone());
                }
                Effect::Exit(code) => {
                    self.exited = Some(*code);
                }
                Effect::RestoreAppFocus(_)
                | Effect::SyncBuiltinBar { .. }
                | Effect::SampleWallpaperBand { .. }
                | Effect::DispatchHotkey { .. }
                | Effect::DispatchMediaKey { .. }
                | Effect::SummonOnboarding { .. }
                | Effect::Log { .. }
                | Effect::NotifyPluginDisabled { .. } => {}
            }
        }
    }
}
