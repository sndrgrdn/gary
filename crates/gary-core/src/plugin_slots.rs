//! M1 `PluginSlots`: per-(PluginId, PluginKind) VM lifecycle, keep-last-good hot reload, and crash budget.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use gary_config::PluginManifest;
use gary_types::{
    Instant, InvariantViolation, PluginId, PluginKind, RestartBudget, RestartOutcome, SlotKey,
    ensure,
};

use crate::effect::Effect;
use crate::timer::{TimerCommand, TimerId, TimerKind, Token, Tokens, VmId};

const RESTART_DELAY: Duration = Duration::from_secs(1);

/// Explicit lifecycle phase for one `(PluginId, PluginKind)` slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlotPhase {
    Stopped,
    Loading {
        vm: VmId,
    },
    Running {
        vm: VmId,
        reloading: Option<VmId>,
    },
    Failed {
        reason: String,
        restart_timer: Token,
    },
    Disabled {
        reason: String,
    },
}

/// Complete record for one plugin slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotRecord {
    pub entry_point: String,
    pub keep_loaded: bool,
    pub phase: SlotPhase,
    pub budget: RestartBudget,
}

/// M1 state machine managing all enabled plugin VM slots.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PluginSlots {
    slots: BTreeMap<SlotKey, SlotRecord>,
}

enum LoadedAction {
    Accept,
    Replace(VmId),
    Ignore,
    Stop,
}

enum FailedAction {
    Ignore,
    KeepRunning(VmId),
    Down(Option<VmId>),
}

impl PluginSlots {
    #[must_use]
    pub fn new() -> Self {
        Self {
            slots: BTreeMap::new(),
        }
    }

    /// Synchronizes enabled deduplicated catalog manifests: stops removed slots, adds & loads eager slots.
    pub fn sync_catalog(
        &mut self,
        enabled: &BTreeSet<PluginId>,
        catalog: &BTreeMap<PluginId, PluginManifest>,
        tokens: &mut Tokens,
        effects: &mut Vec<Effect>,
    ) -> Vec<SlotKey> {
        let mut stopped_slots = Vec::new();
        let mut desired: BTreeMap<SlotKey, (String, bool)> = BTreeMap::new();

        for (id, manifest) in catalog {
            if !enabled.contains(id) {
                continue;
            }
            for &kind in &manifest.kinds {
                if let Some(entry) = manifest.entry_points.get(&kind) {
                    let key = SlotKey::new(id.clone(), kind);
                    let keep = !kind.is_surface() || manifest.keep_loaded.contains(&kind);
                    desired.insert(key, (entry.clone(), keep));
                }
            }
        }

        let removed: Vec<SlotKey> = self
            .slots
            .keys()
            .filter(|key| !desired.contains_key(*key))
            .cloned()
            .collect();
        for key in removed {
            if let Some(rec) = self.slots.remove(&key) {
                emit_stop_effects(&key, &rec.phase, effects);
                stopped_slots.push(key);
            }
        }

        for (key, (entry_point, keep_loaded)) in desired {
            if let Some(existing) = self.slots.get_mut(&key) {
                existing.entry_point = entry_point;
                existing.keep_loaded = keep_loaded;
                if keep_loaded
                    && matches!(existing.phase, SlotPhase::Stopped)
                    && let Some(vm) = tokens.issue_vm()
                {
                    existing.phase = SlotPhase::Loading { vm };
                    effects.push(Effect::StartVm {
                        slot: key,
                        vm,
                        entry_point: existing.entry_point.clone(),
                    });
                }
            } else {
                let phase = if keep_loaded {
                    if let Some(vm) = tokens.issue_vm() {
                        effects.push(Effect::StartVm {
                            slot: key.clone(),
                            vm,
                            entry_point: entry_point.clone(),
                        });
                        SlotPhase::Loading { vm }
                    } else {
                        SlotPhase::Disabled {
                            reason: "token space exhausted".into(),
                        }
                    }
                } else {
                    SlotPhase::Stopped
                };
                self.slots.insert(
                    key,
                    SlotRecord {
                        entry_point,
                        keep_loaded,
                        phase,
                        budget: RestartBudget::default_budget(),
                    },
                );
            }
        }

        stopped_slots
    }

    /// Ensures a surface or stopped slot is loaded (rejecting disabled slots).
    pub fn ensure_loaded(
        &mut self,
        slot: &SlotKey,
        tokens: &mut Tokens,
        effects: &mut Vec<Effect>,
    ) -> Result<(), String> {
        let Some(rec) = self.slots.get_mut(slot) else {
            return Err(format!("plugin slot {slot} is not enabled"));
        };
        match &rec.phase {
            SlotPhase::Disabled { reason } => {
                Err(format!("plugin slot {slot} is disabled: {reason}"))
            }
            SlotPhase::Running { .. } | SlotPhase::Loading { .. } => Ok(()),
            SlotPhase::Stopped | SlotPhase::Failed { .. } => {
                let Some(vm) = tokens.issue_vm() else {
                    return Err("token space exhausted".into());
                };
                let cancel = match &rec.phase {
                    SlotPhase::Failed { restart_timer, .. } => Some(*restart_timer),
                    SlotPhase::Stopped
                    | SlotPhase::Loading { .. }
                    | SlotPhase::Running { .. }
                    | SlotPhase::Disabled { .. } => None,
                };
                if let Some(token) = cancel {
                    effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                        kind: TimerKind::PluginRestart(slot.clone()),
                        token,
                    })));
                }
                rec.phase = SlotPhase::Loading { vm };
                effects.push(Effect::StartVm {
                    slot: slot.clone(),
                    vm,
                    entry_point: rec.entry_point.clone(),
                });
                Ok(())
            }
        }
    }

    /// Triggers a keep-last-good hot reload of one slot (or all slots if `plugin` is `None`).
    pub fn request_reload(
        &mut self,
        plugin: Option<&PluginId>,
        tokens: &mut Tokens,
        effects: &mut Vec<Effect>,
    ) {
        for (key, rec) in &mut self.slots {
            if plugin.is_some_and(|p| &key.plugin != p) {
                continue;
            }
            enum ReloadAction {
                None,
                Running {
                    candidate: VmId,
                    previous: Option<VmId>,
                },
                Restart {
                    vm: VmId,
                    cancel: Token,
                },
                Load {
                    vm: VmId,
                },
            }
            let action = match &rec.phase {
                SlotPhase::Running { reloading, .. } => {
                    let Some(candidate) = tokens.issue_vm() else {
                        continue;
                    };
                    ReloadAction::Running {
                        candidate,
                        previous: *reloading,
                    }
                }
                SlotPhase::Failed { restart_timer, .. } => {
                    let Some(vm) = tokens.issue_vm() else {
                        continue;
                    };
                    ReloadAction::Restart {
                        vm,
                        cancel: *restart_timer,
                    }
                }
                SlotPhase::Disabled { .. } => {
                    let Some(vm) = tokens.issue_vm() else {
                        continue;
                    };
                    ReloadAction::Load { vm }
                }
                SlotPhase::Stopped | SlotPhase::Loading { .. } => ReloadAction::None,
            };
            let entry_point = rec.entry_point.clone();
            match action {
                ReloadAction::None => {}
                ReloadAction::Running {
                    candidate,
                    previous,
                } => {
                    if let Some(previous) = previous {
                        effects.push(Effect::StopVm {
                            slot: key.clone(),
                            vm: previous,
                        });
                    }
                    if let SlotPhase::Running { reloading, .. } = &mut rec.phase {
                        *reloading = Some(candidate);
                    }
                    effects.push(Effect::StartVm {
                        slot: key.clone(),
                        vm: candidate,
                        entry_point,
                    });
                }
                ReloadAction::Restart { vm, cancel } => {
                    effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                        kind: TimerKind::PluginRestart(key.clone()),
                        token: cancel,
                    })));
                    rec.budget.reset();
                    rec.phase = SlotPhase::Loading { vm };
                    effects.push(Effect::StartVm {
                        slot: key.clone(),
                        vm,
                        entry_point,
                    });
                }
                ReloadAction::Load { vm } => {
                    rec.budget.reset();
                    rec.phase = SlotPhase::Loading { vm };
                    effects.push(Effect::StartVm {
                        slot: key.clone(),
                        vm,
                        entry_point,
                    });
                }
            }
        }
    }

    /// Handles a VM becoming ready. Returns whether the load was accepted as running.
    /// Duplicate `VmLoaded` for an already-running VM is a harmless no-op (never kills the live VM).
    pub fn on_vm_loaded(&mut self, slot: &SlotKey, vm: VmId, effects: &mut Vec<Effect>) -> bool {
        let Some(rec) = self.slots.get_mut(slot) else {
            effects.push(Effect::StopVm {
                slot: slot.clone(),
                vm,
            });
            return false;
        };
        let action = match &rec.phase {
            SlotPhase::Loading { vm: expected } if *expected == vm => LoadedAction::Accept,
            SlotPhase::Running {
                vm: old_vm,
                reloading: Some(candidate),
            } if *candidate == vm => LoadedAction::Replace(*old_vm),
            SlotPhase::Running { vm: current, .. } if *current == vm => LoadedAction::Ignore,
            SlotPhase::Loading { .. }
            | SlotPhase::Running { .. }
            | SlotPhase::Failed { .. }
            | SlotPhase::Disabled { .. }
            | SlotPhase::Stopped => LoadedAction::Stop,
        };
        match action {
            LoadedAction::Accept => {
                rec.phase = SlotPhase::Running {
                    vm,
                    reloading: None,
                };
                true
            }
            LoadedAction::Replace(old_vm) => {
                rec.phase = SlotPhase::Running {
                    vm,
                    reloading: None,
                };
                effects.push(Effect::StopVm {
                    slot: slot.clone(),
                    vm: old_vm,
                });
                true
            }
            LoadedAction::Ignore => false,
            LoadedAction::Stop => {
                effects.push(Effect::StopVm {
                    slot: slot.clone(),
                    vm,
                });
                false
            }
        }
    }

    /// Handles VM startup/runtime failure with keep-last-good preservation and `RestartBudget`.
    /// Returns whether the active slot was taken down.
    pub fn on_vm_failed(
        &mut self,
        slot: &SlotKey,
        vm: VmId,
        reason: String,
        now: Instant,
        tokens: &mut Tokens,
        effects: &mut Vec<Effect>,
    ) -> bool {
        let Some(rec) = self.slots.get_mut(slot) else {
            return false;
        };
        let action = match &rec.phase {
            SlotPhase::Running {
                vm: running_vm,
                reloading: Some(candidate),
            } if *candidate == vm && *running_vm != vm => FailedAction::KeepRunning(*running_vm),
            SlotPhase::Loading { vm: current } | SlotPhase::Running { vm: current, .. }
                if *current == vm =>
            {
                let candidate = match &rec.phase {
                    SlotPhase::Running {
                        reloading: Some(candidate),
                        ..
                    } => Some(*candidate),
                    SlotPhase::Running {
                        reloading: None, ..
                    }
                    | SlotPhase::Loading { .. }
                    | SlotPhase::Failed { .. }
                    | SlotPhase::Disabled { .. }
                    | SlotPhase::Stopped => None,
                };
                FailedAction::Down(candidate)
            }
            SlotPhase::Loading { .. }
            | SlotPhase::Running { .. }
            | SlotPhase::Failed { .. }
            | SlotPhase::Disabled { .. }
            | SlotPhase::Stopped => FailedAction::Ignore,
        };
        match action {
            FailedAction::Ignore => false,
            FailedAction::KeepRunning(running_vm) => {
                rec.phase = SlotPhase::Running {
                    vm: running_vm,
                    reloading: None,
                };
                effects.push(Effect::Log {
                    level: "warn",
                    message: format!("reload failed for {slot}, keeping running VM: {reason}"),
                });
                false
            }
            FailedAction::Down(candidate) => {
                if let Some(candidate_vm) = candidate {
                    effects.push(Effect::StopVm {
                        slot: slot.clone(),
                        vm: candidate_vm,
                    });
                }
                match rec.budget.record(now) {
                    RestartOutcome::Allow { .. } => {
                        if let Some(token) = tokens.issue() {
                            rec.phase = SlotPhase::Failed {
                                reason: reason.clone(),
                                restart_timer: token,
                            };
                            effects.push(Effect::Timer(TimerCommand::Arm {
                                id: TimerId {
                                    kind: TimerKind::PluginRestart(slot.clone()),
                                    token,
                                },
                                after: RESTART_DELAY,
                            }));
                        } else {
                            rec.phase = SlotPhase::Disabled {
                                reason: format!("{reason} (token space exhausted)"),
                            };
                            effects.push(Effect::NotifyPluginDisabled {
                                plugin: slot.plugin.clone(),
                                reason,
                            });
                        }
                    }
                    RestartOutcome::Exhausted { .. } => {
                        rec.phase = SlotPhase::Disabled {
                            reason: reason.clone(),
                        };
                        effects.push(Effect::NotifyPluginDisabled {
                            plugin: slot.plugin.clone(),
                            reason,
                        });
                    }
                }
                true
            }
        }
    }

    /// Handles a restart timer firing; stale tokens are ignored.
    pub fn on_restart_timer(
        &mut self,
        slot: &SlotKey,
        token: Token,
        tokens: &mut Tokens,
        effects: &mut Vec<Effect>,
    ) {
        let Some(rec) = self.slots.get_mut(slot) else {
            return;
        };
        match &rec.phase {
            SlotPhase::Failed { restart_timer, .. } if *restart_timer == token => {}
            SlotPhase::Failed { .. }
            | SlotPhase::Stopped
            | SlotPhase::Loading { .. }
            | SlotPhase::Running { .. }
            | SlotPhase::Disabled { .. } => return,
        }
        let Some(vm) = tokens.issue_vm() else {
            return;
        };
        rec.phase = SlotPhase::Loading { vm };
        effects.push(Effect::StartVm {
            slot: slot.clone(),
            vm,
            entry_point: rec.entry_point.clone(),
        });
    }

    /// Stops every VM and cancels every restart timer on shell shutdown.
    pub fn stop_all(&mut self, effects: &mut Vec<Effect>) {
        let all = std::mem::take(&mut self.slots);
        for (key, rec) in all {
            emit_stop_effects(&key, &rec.phase, effects);
        }
    }

    /// True when `slot` exists and currently has a live running VM.
    #[must_use]
    pub fn is_running(&self, slot: &SlotKey) -> bool {
        matches!(
            self.slots.get(slot).map(|rec| &rec.phase),
            Some(SlotPhase::Running { .. })
        )
    }

    /// Set of currently running slots.
    #[must_use]
    pub fn running_slots(&self) -> BTreeSet<SlotKey> {
        self.slots
            .iter()
            .filter(|(_, rec)| matches!(rec.phase, SlotPhase::Running { .. }))
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Set of currently disabled slots.
    #[must_use]
    pub fn disabled_slots(&self) -> BTreeSet<SlotKey> {
        self.slots
            .iter()
            .filter(|(_, rec)| matches!(rec.phase, SlotPhase::Disabled { .. }))
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// True if any custom `bar` plugin currently has a live running VM.
    #[must_use]
    pub fn custom_bar_running(&self) -> bool {
        self.slots.iter().any(|(key, rec)| {
            key.kind == PluginKind::Bar && matches!(rec.phase, SlotPhase::Running { .. })
        })
    }

    #[must_use]
    pub fn get(&self, slot: &SlotKey) -> Option<&SlotRecord> {
        self.slots.get(slot)
    }

    #[must_use]
    pub fn slots(&self) -> &BTreeMap<SlotKey, SlotRecord> {
        &self.slots
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let mut active_vms = BTreeSet::new();
        let mut restart_timers = BTreeSet::new();
        for (key, rec) in &self.slots {
            rec.budget.check_invariants()?;
            match &rec.phase {
                SlotPhase::Stopped => {
                    ensure(!rec.keep_loaded, "PluginSlots", || {
                        format!("keep_loaded slot {key} is Stopped")
                    })?;
                }
                SlotPhase::Loading { vm } => {
                    ensure(active_vms.insert(*vm), "PluginSlots", || {
                        format!("duplicate VmId {vm}")
                    })?;
                }
                SlotPhase::Running { vm, reloading } => {
                    ensure(active_vms.insert(*vm), "PluginSlots", || {
                        format!("duplicate VmId {vm}")
                    })?;
                    if let Some(candidate) = reloading {
                        ensure(candidate != vm, "PluginSlots", || {
                            format!("slot {key} reloading same vm {vm}")
                        })?;
                        ensure(active_vms.insert(*candidate), "PluginSlots", || {
                            format!("duplicate candidate VmId {candidate}")
                        })?;
                    }
                }
                SlotPhase::Failed {
                    reason,
                    restart_timer,
                } => {
                    ensure(!reason.is_empty(), "PluginSlots", || {
                        format!("slot {key} Failed with empty reason")
                    })?;
                    ensure(restart_timers.insert(*restart_timer), "PluginSlots", || {
                        format!("duplicate restart timer token {restart_timer}")
                    })?;
                }
                SlotPhase::Disabled { reason } => {
                    ensure(!reason.is_empty(), "PluginSlots", || {
                        format!("slot {key} Disabled with empty reason")
                    })?;
                }
            }
        }
        Ok(())
    }
}

fn emit_stop_effects(key: &SlotKey, phase: &SlotPhase, effects: &mut Vec<Effect>) {
    match phase {
        SlotPhase::Loading { vm } => {
            effects.push(Effect::StopVm {
                slot: key.clone(),
                vm: *vm,
            });
        }
        SlotPhase::Running { vm, reloading } => {
            effects.push(Effect::StopVm {
                slot: key.clone(),
                vm: *vm,
            });
            if let Some(candidate) = reloading {
                effects.push(Effect::StopVm {
                    slot: key.clone(),
                    vm: *candidate,
                });
            }
        }
        SlotPhase::Failed { restart_timer, .. } => {
            effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                kind: TimerKind::PluginRestart(key.clone()),
                token: *restart_timer,
            })));
        }
        SlotPhase::Stopped | SlotPhase::Disabled { .. } => {}
    }
}
