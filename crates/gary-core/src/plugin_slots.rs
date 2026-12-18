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
        restart_timer: Option<Token>,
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
    ) -> (Vec<Effect>, Vec<SlotKey>) {
        let mut effects = Vec::new();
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
            .filter(|k| !desired.contains_key(*k))
            .cloned()
            .collect();
        for key in removed {
            if let Some(rec) = self.slots.remove(&key) {
                emit_stop_effects(&key, &rec.phase, &mut effects);
                stopped_slots.push(key);
            }
        }

        for (key, (entry_point, keep_loaded)) in desired {
            if let Some(existing) = self.slots.get_mut(&key) {
                existing.entry_point = entry_point;
                existing.keep_loaded = keep_loaded;
                if keep_loaded && matches!(existing.phase, SlotPhase::Stopped) {
                    let vm = tokens.issue_vm();
                    existing.phase = SlotPhase::Loading { vm };
                    effects.push(Effect::StartVm {
                        slot: key,
                        vm,
                        entry_point: existing.entry_point.clone(),
                    });
                }
            } else {
                let phase = if keep_loaded {
                    let vm = tokens.issue_vm();
                    effects.push(Effect::StartVm {
                        slot: key.clone(),
                        vm,
                        entry_point: entry_point.clone(),
                    });
                    SlotPhase::Loading { vm }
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

        (effects, stopped_slots)
    }

    /// Ensures a surface or stopped slot is loaded (rejecting disabled slots).
    pub fn ensure_loaded(
        &mut self,
        slot: &SlotKey,
        tokens: &mut Tokens,
    ) -> Result<Vec<Effect>, String> {
        let Some(rec) = self.slots.get_mut(slot) else {
            return Err(format!("plugin slot {slot} is not enabled"));
        };
        match &rec.phase {
            SlotPhase::Disabled { reason } => {
                Err(format!("plugin slot {slot} is disabled: {reason}"))
            }
            SlotPhase::Running { .. } | SlotPhase::Loading { .. } => Ok(Vec::new()),
            SlotPhase::Stopped | SlotPhase::Failed { .. } => {
                let mut effects = Vec::new();
                if let SlotPhase::Failed {
                    restart_timer: Some(tok),
                    ..
                } = rec.phase
                {
                    effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                        kind: TimerKind::PluginRestart(slot.clone()),
                        token: tok,
                    })));
                }
                let vm = tokens.issue_vm();
                rec.phase = SlotPhase::Loading { vm };
                effects.push(Effect::StartVm {
                    slot: slot.clone(),
                    vm,
                    entry_point: rec.entry_point.clone(),
                });
                Ok(effects)
            }
        }
    }

    /// Triggers a keep-last-good hot reload of one slot (or all slots if `plugin` is `None`).
    pub fn request_reload(
        &mut self,
        plugin: Option<&PluginId>,
        tokens: &mut Tokens,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        for (key, rec) in &mut self.slots {
            if plugin.is_some_and(|p| &key.plugin != p) {
                continue;
            }
            match &mut rec.phase {
                SlotPhase::Running { reloading, .. } => {
                    if let Some(prev_cand) = reloading.take() {
                        effects.push(Effect::StopVm {
                            slot: key.clone(),
                            vm: prev_cand,
                        });
                    }
                    let cand = tokens.issue_vm();
                    *reloading = Some(cand);
                    effects.push(Effect::StartVm {
                        slot: key.clone(),
                        vm: cand,
                        entry_point: rec.entry_point.clone(),
                    });
                }
                SlotPhase::Failed { restart_timer, .. } => {
                    if let Some(tok) = restart_timer.take() {
                        effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                            kind: TimerKind::PluginRestart(key.clone()),
                            token: tok,
                        })));
                    }
                    rec.budget.reset();
                    let vm = tokens.issue_vm();
                    rec.phase = SlotPhase::Loading { vm };
                    effects.push(Effect::StartVm {
                        slot: key.clone(),
                        vm,
                        entry_point: rec.entry_point.clone(),
                    });
                }
                SlotPhase::Disabled { .. } => {
                    rec.budget.reset();
                    let vm = tokens.issue_vm();
                    rec.phase = SlotPhase::Loading { vm };
                    effects.push(Effect::StartVm {
                        slot: key.clone(),
                        vm,
                        entry_point: rec.entry_point.clone(),
                    });
                }
                SlotPhase::Stopped | SlotPhase::Loading { .. } => {}
            }
        }
        effects
    }

    /// Handles a VM becoming ready. Returns `(effects, accepted_as_running)`.
    /// Duplicate `VmLoaded` for an already-running VM is a harmless no-op (never kills the live VM).
    pub fn on_vm_loaded(&mut self, slot: &SlotKey, vm: VmId) -> (Vec<Effect>, bool) {
        let Some(rec) = self.slots.get_mut(slot) else {
            return (
                vec![Effect::StopVm {
                    slot: slot.clone(),
                    vm,
                }],
                false,
            );
        };
        match &rec.phase {
            SlotPhase::Loading { vm: expected } if *expected == vm => {
                rec.phase = SlotPhase::Running {
                    vm,
                    reloading: None,
                };
                (Vec::new(), true)
            }
            SlotPhase::Running {
                vm: old_vm,
                reloading: Some(cand),
            } if *cand == vm => {
                let old = *old_vm;
                rec.phase = SlotPhase::Running {
                    vm,
                    reloading: None,
                };
                (
                    vec![Effect::StopVm {
                        slot: slot.clone(),
                        vm: old,
                    }],
                    true,
                )
            }
            // Duplicate VmLoaded for the currently active VM: ignore without stopping it.
            SlotPhase::Running { vm: cur, .. } if *cur == vm => (Vec::new(), false),
            _ => (
                vec![Effect::StopVm {
                    slot: slot.clone(),
                    vm,
                }],
                false,
            ),
        }
    }

    /// Handles VM startup/runtime failure with keep-last-good preservation and `RestartBudget`.
    /// Returns `(effects, took_down_active_slot)`.
    pub fn on_vm_failed(
        &mut self,
        slot: &SlotKey,
        vm: VmId,
        reason: String,
        now: Instant,
        tokens: &mut Tokens,
    ) -> (Vec<Effect>, bool) {
        let Some(rec) = self.slots.get_mut(slot) else {
            return (Vec::new(), false);
        };
        match &mut rec.phase {
            SlotPhase::Running {
                vm: running_vm,
                reloading: Some(cand),
            } if *cand == vm && *running_vm != vm => {
                rec.phase = SlotPhase::Running {
                    vm: *running_vm,
                    reloading: None,
                };
                (
                    vec![Effect::Log {
                        level: "warn",
                        message: format!("reload failed for {slot}, keeping running VM: {reason}"),
                    }],
                    false,
                )
            }
            SlotPhase::Loading { vm: cur } | SlotPhase::Running { vm: cur, .. } if *cur == vm => {
                let mut effects = Vec::new();
                if let SlotPhase::Running {
                    reloading: Some(cand),
                    ..
                } = rec.phase
                {
                    effects.push(Effect::StopVm {
                        slot: slot.clone(),
                        vm: cand,
                    });
                }
                match rec.budget.record(now) {
                    RestartOutcome::Allow { .. } => {
                        let token = tokens.issue();
                        rec.phase = SlotPhase::Failed {
                            reason: reason.clone(),
                            restart_timer: Some(token),
                        };
                        effects.push(Effect::Timer(TimerCommand::Arm {
                            id: TimerId {
                                kind: TimerKind::PluginRestart(slot.clone()),
                                token,
                            },
                            after: RESTART_DELAY,
                        }));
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
                (effects, true)
            }
            _ => (Vec::new(), false),
        }
    }

    /// Handles a restart timer firing; stale tokens are ignored.
    pub fn on_restart_timer(
        &mut self,
        slot: &SlotKey,
        token: Token,
        tokens: &mut Tokens,
    ) -> Vec<Effect> {
        let Some(rec) = self.slots.get_mut(slot) else {
            return Vec::new();
        };
        if matches!(
            rec.phase,
            SlotPhase::Failed {
                restart_timer: Some(expected),
                ..
            } if expected == token
        ) {
            let vm = tokens.issue_vm();
            rec.phase = SlotPhase::Loading { vm };
            vec![Effect::StartVm {
                slot: slot.clone(),
                vm,
                entry_point: rec.entry_point.clone(),
            }]
        } else {
            Vec::new()
        }
    }

    /// Stops every VM and cancels every restart timer on shell shutdown.
    pub fn stop_all(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        let all = std::mem::take(&mut self.slots);
        for (key, rec) in all {
            emit_stop_effects(&key, &rec.phase, &mut effects);
        }
        effects
    }

    /// True when `slot` exists and currently has a live running VM.
    #[must_use]
    pub fn is_running(&self, slot: &SlotKey) -> bool {
        matches!(
            self.slots.get(slot).map(|r| &r.phase),
            Some(SlotPhase::Running { .. })
        )
    }

    /// Set of currently disabled slots.
    #[must_use]
    pub fn disabled_slots(&self) -> BTreeSet<SlotKey> {
        self.slots
            .iter()
            .filter(|(_, r)| matches!(r.phase, SlotPhase::Disabled { .. }))
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// True if any custom `bar` plugin currently has a live running VM.
    #[must_use]
    pub fn custom_bar_running(&self) -> bool {
        self.slots.iter().any(|(k, rec)| {
            k.kind == PluginKind::Bar && matches!(rec.phase, SlotPhase::Running { .. })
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
                    if let Some(cand) = reloading {
                        ensure(cand != vm, "PluginSlots", || {
                            format!("slot {key} reloading same vm {vm}")
                        })?;
                        ensure(active_vms.insert(*cand), "PluginSlots", || {
                            format!("duplicate candidate VmId {cand}")
                        })?;
                    }
                }
                SlotPhase::Failed { .. } | SlotPhase::Disabled { .. } => {}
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
            if let Some(cand) = reloading {
                effects.push(Effect::StopVm {
                    slot: key.clone(),
                    vm: *cand,
                });
            }
        }
        SlotPhase::Failed {
            restart_timer: Some(tok),
            ..
        } => {
            effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                kind: TimerKind::PluginRestart(key.clone()),
                token: *tok,
            })));
        }
        SlotPhase::Stopped | SlotPhase::Failed { .. } | SlotPhase::Disabled { .. } => {}
    }
}
