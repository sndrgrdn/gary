//! Plugin VM lifecycle: catalog binding checks, in-place reload vs fresh cold-start VM,
//! prewarming, and dynamic hotkey cleanup for [`ShellDriver`].

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use gary_config::PluginManifest;
use gary_core::{Event, VmId};
use gary_script::{CapabilityBinder, HostBinder, PluginVm, PluginVmConfig};
use gary_types::{Instant, SlotKey};
use rune_psychoscript::Sources;

use crate::disk::cached_builtin;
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

        let desired = ManifestBindings {
            allowed_uses: manifest.uses.get(&slot.kind).cloned().unwrap_or_default(),
            subscribed_topics: manifest
                .subscribes
                .get(&slot.kind)
                .cloned()
                .unwrap_or_default(),
            entry_point: entry_point.to_owned(),
        };

        if PluginManifest::is_wasm_entry(entry_point) {
            self.start_wasm_slot(now, slot, vm_id, desired, next);
            return;
        }

        let cached = cached_builtin(&slot.plugin);
        let sources = if let Some(bundle) = &cached {
            bundle.sources.clone()
        } else if let Some(root) = self.plugin_roots.get(&slot.plugin) {
            match Sources::from_dir(root) {
                Ok(s) => s.entry(entry_point),
                Err(e) => {
                    next.push_back(Event::VmFailed {
                        slot,
                        vm: vm_id,
                        reason: e.to_string(),
                    });
                    return;
                }
            }
        } else {
            next.push_back(Event::VmFailed {
                slot,
                vm: vm_id,
                reason: "plugin source directory not found".to_owned(),
            });
            return;
        };

        let existing_bindings_match = self
            .vms
            .get(&slot)
            .is_some_and(|existing| existing.bindings == desired);

        if existing_bindings_match
            && let Some(existing) = self.vms.get_mut(&slot)
            && let SlotRuntime::Script(vm) = &existing.runtime
        {
            let result = if let Some(bundle) = &cached {
                vm.reload_compiled(
                    bundle.sources.clone(),
                    bundle.compiled.clone(),
                    Duration::ZERO,
                )
            } else {
                vm.reload(sources)
            };
            let outcome = match result {
                Ok(_outcome) => {
                    existing.vm_id = vm_id;
                    vm.trim_idle();
                    vm.prewarm();
                    Ok(())
                }
                Err(err) => Err(err.message),
            };
            match outcome {
                Ok(()) => {
                    self.queue_clear_slot_hotkeys(&slot, next);
                    self.release_slot_input_holds(&slot);
                    self.mark_slot_dirty(&slot);
                    next.push_back(Event::VmLoaded { slot, vm: vm_id });
                }
                Err(reason) => {
                    next.push_back(Event::VmFailed {
                        slot,
                        vm: vm_id,
                        reason,
                    });
                }
            }
            return;
        }

        let caps_dyn: Arc<dyn CapabilityBinder> =
            Arc::clone(&self.capabilities) as Arc<dyn CapabilityBinder>;
        let binder = HostBinder {
            slot: slot.clone(),
            allowed_uses: desired.allowed_uses.clone(),
            subscribed_topics: desired.subscribed_topics.clone(),
            bridge: Arc::clone(&self.bridge),
            capabilities: Some(caps_dyn),
        };

        let vm = PluginVm::start(
            slot.clone(),
            sources,
            binder,
            Some(Arc::clone(&self.symbols)),
            PluginVmConfig::default(),
        );
        if let Some(err) = vm.error() {
            // Catalog bindings changed (e.g. a revoked capability): never keep serving the
            // old VM whose HostBinder still has the stale permissions.
            self.evict_loaded_slot(now, &slot, next);
            next.push_back(Event::VmFailed {
                slot,
                vm: vm_id,
                reason: err.message,
            });
            return;
        }
        vm.prewarm();
        self.clear_wasm_timers_for(&slot);
        let previous = self.vms.insert(
            slot.clone(),
            LoadedVm {
                vm_id,
                runtime: SlotRuntime::Script(std::rc::Rc::new(vm)),
                bindings: desired,
            },
        );
        if previous.is_some() {
            self.queue_clear_slot_hotkeys(&slot, next);
            self.release_slot_input_holds(&slot);
        }
        self.mark_slot_dirty(&slot);
        next.push_back(Event::VmLoaded { slot, vm: vm_id });
    }

    pub(crate) fn remove_loaded_slot(
        &mut self,
        now: Instant,
        slot: &SlotKey,
        clear_hotkeys: bool,
        next: &mut VecDeque<Event>,
    ) {
        if let Some(removed) = self.vms.remove(slot) {
            self.clear_wasm_timers_for(slot);
            self.wasm_async.purge_slot(slot);
            self.open_wasm_surfaces.retain(|(owner, _)| owner != slot);
            if removed.runtime.is_wasm() {
                self.platform.stop_plugin_resources(&slot.to_string());
            }
            if clear_hotkeys {
                self.queue_clear_slot_hotkeys(slot, next);
            }
            self.release_slot_input_holds(slot);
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
