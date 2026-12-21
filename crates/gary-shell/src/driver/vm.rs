//! Native plugin slot lifecycle: instantiation from `builtins`, topic seeding, initial effect
//! execution, eviction, and dynamic hotkey cleanup for [`ShellDriver`].

use std::collections::VecDeque;

use gary_core::{Event, VmId};
use gary_types::{Instant, SlotKey};

use crate::driver::{LoadedVm, ManifestBindings, ShellDriver, SlotRuntime};

impl ShellDriver {
    pub(crate) fn start_vm(
        &mut self,
        now: Instant,
        slot: SlotKey,
        vm_id: VmId,
        entry_point: &str,
        next: &mut VecDeque<Event>,
    ) {
        let Some(manifest) = self.shell.catalog().get(&slot.plugin).cloned() else {
            next.push_back(Event::VmFailed {
                slot,
                vm: vm_id,
                reason: "manifest missing".to_owned(),
            });
            return;
        };
        let Some(builtin) = self
            .builtins
            .iter()
            .rev()
            .find(|b| b.manifest.id == slot.plugin)
        else {
            next.push_back(Event::VmFailed {
                slot,
                vm: vm_id,
                reason: "built-in widget not registered".to_owned(),
            });
            return;
        };

        let desired = ManifestBindings {
            allowed_uses: manifest.uses.get(&slot.kind).cloned().unwrap_or_default(),
            subscribed_topics: manifest
                .subscribes
                .get(&slot.kind)
                .cloned()
                .unwrap_or_default(),
            entry_point: entry_point.to_owned(),
        };

        let instantiate = builtin.instantiate;
        let dyn_slot = match instantiate() {
            Ok(s) => s,
            Err(err) => {
                self.evict_loaded_slot(now, &slot, next);
                next.push_back(Event::VmFailed {
                    slot,
                    vm: vm_id,
                    reason: err.to_string(),
                });
                return;
            }
        };

        let runtime = SlotRuntime::new(dyn_slot);
        let boot_effects = match self.seed_native_slot(&runtime, &desired) {
            Ok(effects) => effects,
            Err(err) => {
                self.evict_loaded_slot(now, &slot, next);
                next.push_back(Event::VmFailed {
                    slot,
                    vm: vm_id,
                    reason: err.to_string(),
                });
                return;
            }
        };

        self.clear_plugin_timers_for(&slot);
        self.native_async.purge_slot(&slot);
        let previous = self.vms.insert(
            slot.clone(),
            LoadedVm {
                vm_id,
                runtime,
                bindings: desired,
            },
        );
        if previous.is_some() {
            self.platform.stop_plugin_resources(&slot.to_string());
            self.queue_clear_slot_hotkeys(&slot, next);
        }
        self.mark_slot_dirty(&slot);
        next.push_back(Event::VmLoaded {
            slot: slot.clone(),
            vm: vm_id,
        });
        if !boot_effects.is_empty() {
            self.apply_native_effects(now, &slot, boot_effects, next);
        }
    }

    pub(crate) fn remove_loaded_slot(
        &mut self,
        now: Instant,
        slot: &SlotKey,
        clear_hotkeys: bool,
        next: &mut VecDeque<Event>,
    ) {
        if self.vms.remove(slot).is_some() {
            self.clear_plugin_timers_for(slot);
            self.native_async.purge_slot(slot);
            self.open_surfaces.retain(|(owner, _)| owner != slot);
            self.platform.stop_plugin_resources(&slot.to_string());
            if clear_hotkeys {
                self.queue_clear_slot_hotkeys(slot, next);
            }
            if !self.has_plugin_vm(&slot.plugin) {
                self.platform
                    .stop_plugin_resources(&slot.plugin.to_string());
                self.release_awake_owner_if_gone(now, &slot.plugin, next);
            }
            self.mark_slot_dirty(slot);
        }
    }

    pub(crate) fn evict_loaded_slot(
        &mut self,
        now: Instant,
        slot: &SlotKey,
        next: &mut VecDeque<Event>,
    ) {
        self.remove_loaded_slot(now, slot, true, next);
    }

    pub(crate) fn queue_clear_slot_hotkeys(&self, slot: &SlotKey, next: &mut VecDeque<Event>) {
        let ids: Vec<String> = self
            .shell
            .input_gates()
            .emitted_hotkeys()
            .keys()
            .filter(|(owner, _)| owner == slot)
            .map(|(_, id)| id.clone())
            .collect();
        for id in ids {
            next.push_back(Event::UnregisterPluginHotkey {
                slot: slot.clone(),
                id,
            });
        }
    }
}
