//! Wasm Component slot lifecycle, host-command execution, UI event dispatch, and timers
//! for [`ShellDriver`].

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gary_core::{Event, VmId};
use gary_types::{Instant, SlotKey, SurfaceAddress, SurfaceName};
use gary_wasm::{HostCommand, UiEvent, UiEventSink, WasmEngine, WasmPluginSlot};

use crate::driver::{LoadedVm, ManifestBindings, ShellDriver, SlotRuntime};

impl ShellDriver {
    /// Installs a wake callback fired whenever a live Wasm UI control queues an event.
    pub fn set_ui_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.ui_wake = Some(wake);
    }

    /// Queues a Wasm UI event to be dispatched on the next flush/frame turn.
    pub fn enqueue_wasm_ui_event(&mut self, slot: SlotKey, ev: UiEvent) {
        self.wasm_ui_queue.borrow_mut().push((slot, ev));
        if let Some(ref wake) = self.ui_wake {
            wake();
        }
    }

    pub(crate) fn wasm_event_sink(&self, slot: &SlotKey) -> UiEventSink {
        let queue = Rc::clone(&self.wasm_ui_queue);
        let slot_key = slot.clone();
        let wake = self.ui_wake.clone();
        Rc::new(move |ev| {
            queue.borrow_mut().push((slot_key.clone(), ev));
            if let Some(ref cb) = wake {
                cb();
            }
        })
    }

    pub(crate) fn clear_wasm_timers_for(&mut self, slot: &SlotKey) {
        self.wasm_timers.retain(|(owner, _), _| owner != slot);
    }

    pub(crate) fn start_wasm_slot(
        &mut self,
        slot: SlotKey,
        vm_id: VmId,
        desired: ManifestBindings,
        next: &mut VecDeque<Event>,
    ) {
        let Some(root) = self.plugin_roots.get(&slot.plugin).cloned() else {
            next.push_back(Event::VmFailed {
                slot,
                vm: vm_id,
                reason: "plugin root directory not found".to_owned(),
            });
            return;
        };
        let wasm_path = root.join(&desired.entry_point);
        if self.wasm_engine.is_none() {
            match WasmEngine::new() {
                Ok(engine) => self.wasm_engine = Some(engine),
                Err(err) => {
                    next.push_back(Event::VmFailed {
                        slot,
                        vm: vm_id,
                        reason: err.to_string(),
                    });
                    return;
                }
            }
        }
        let Some(ref engine) = self.wasm_engine else {
            return;
        };

        let mut wasm_slot = match WasmPluginSlot::load_file(
            engine,
            &wasm_path,
            slot.to_string(),
            Arc::clone(&self.platform),
            desired.allowed_uses.clone(),
        ) {
            Ok(s) => s,
            Err(err) => {
                if self.vms.remove(&slot).is_some() {
                    self.clear_wasm_timers_for(&slot);
                    self.queue_clear_slot_hotkeys(&slot, next);
                    self.release_slot_input_holds(&slot);
                    self.mark_slot_dirty(&slot);
                }
                next.push_back(Event::VmFailed {
                    slot,
                    vm: vm_id,
                    reason: err.to_string(),
                });
                return;
            }
        };

        if let Err(err) = wasm_slot.seed_platform_topics(None) {
            next.push_back(Event::VmFailed {
                slot,
                vm: vm_id,
                reason: err.to_string(),
            });
            return;
        }
        let boot_cmds = wasm_slot.drain_commands();
        self.clear_wasm_timers_for(&slot);
        let previous = self.vms.insert(
            slot.clone(),
            LoadedVm {
                vm_id,
                runtime: SlotRuntime::Wasm(Rc::new(RefCell::new(wasm_slot))),
                bindings: desired,
            },
        );
        if previous.is_some() {
            self.queue_clear_slot_hotkeys(&slot, next);
            self.release_slot_input_holds(&slot);
        }
        if !boot_cmds.is_empty() {
            self.apply_wasm_commands(self.last_now, &slot, boot_cmds, next);
        }
        self.mark_slot_dirty(&slot);
        next.push_back(Event::VmLoaded { slot, vm: vm_id });
    }

    pub(crate) fn apply_wasm_commands(
        &mut self,
        now: Instant,
        slot: &SlotKey,
        commands: Vec<HostCommand>,
        next: &mut VecDeque<Event>,
    ) {
        for cmd in commands {
            match cmd {
                HostCommand::ScreenSummon(surface) => {
                    if let Ok(surf) = SurfaceName::parse(&surface) {
                        let addr = SurfaceAddress::new(slot.plugin.clone(), surf);
                        self.handle_surface_request(now, slot, addr, false, next);
                    }
                }
                HostCommand::ScreenToggle(surface) => {
                    if let Ok(surf) = SurfaceName::parse(&surface) {
                        let addr = SurfaceAddress::new(slot.plugin.clone(), surf);
                        self.handle_surface_request(now, slot, addr, true, next);
                    }
                }
                HostCommand::ScreenHide(surface) => {
                    if let Ok(surf) = SurfaceName::parse(&surface) {
                        let addr = SurfaceAddress::new(slot.plugin.clone(), surf);
                        next.push_back(Event::HideSurface { address: addr });
                    }
                }
                HostCommand::TimerAfter { token, delay_ms } => {
                    let deadline = now.saturating_add(Duration::from_millis(delay_ms.max(1)));
                    self.wasm_timers.insert((slot.clone(), token), deadline);
                }
                HostCommand::TimerCancel(token) => {
                    self.wasm_timers.remove(&(slot.clone(), token));
                }
            }
        }
    }

    pub(crate) fn drain_wasm_ui_events(
        &mut self,
        now: Instant,
        queue: &mut VecDeque<Event>,
    ) -> bool {
        let events = std::mem::take(&mut *self.wasm_ui_queue.borrow_mut());
        if events.is_empty() {
            return false;
        }
        for (slot, ev) in events {
            let Some(loaded) = self.vms.get(&slot) else {
                continue;
            };
            let SlotRuntime::Wasm(w) = &loaded.runtime else {
                continue;
            };
            let w = Rc::clone(w);
            let cmds = {
                let mut guard = w.borrow_mut();
                match guard.on_ui_event(ev) {
                    Ok(()) => guard.drain_commands(),
                    Err(err) => {
                        eprintln!("gary: wasm ui event ({slot}): {err}");
                        Vec::new()
                    }
                }
            };
            if !cmds.is_empty() {
                self.apply_wasm_commands(now, &slot, cmds, queue);
            }
            self.mark_slot_dirty(&slot);
        }
        true
    }

    pub(crate) fn fire_due_wasm_timers(
        &mut self,
        now: Instant,
        queue: &mut VecDeque<Event>,
    ) -> usize {
        let due: Vec<(SlotKey, u64)> = self
            .wasm_timers
            .iter()
            .filter(|(_, deadline)| **deadline <= now)
            .map(|(k, _)| k.clone())
            .collect();
        let count = due.len();
        for (slot, token) in due {
            self.wasm_timers.remove(&(slot.clone(), token));
            let Some(loaded) = self.vms.get(&slot) else {
                continue;
            };
            let SlotRuntime::Wasm(w) = &loaded.runtime else {
                continue;
            };
            let w = Rc::clone(w);
            let cmds = {
                let mut guard = w.borrow_mut();
                match guard.on_timer(token) {
                    Ok(()) => guard.drain_commands(),
                    Err(err) => {
                        eprintln!("gary: wasm timer ({slot} #{token}): {err}");
                        Vec::new()
                    }
                }
            };
            if !cmds.is_empty() {
                self.apply_wasm_commands(now, &slot, cmds, queue);
            }
            self.mark_slot_dirty(&slot);
        }
        count
    }

    pub(crate) fn drain_wasm_logs(&self) -> Vec<(SlotKey, String)> {
        let mut out = Vec::new();
        for (slot, loaded) in &self.vms {
            if let SlotRuntime::Wasm(w) = &loaded.runtime
                && let Ok(mut guard) = w.try_borrow_mut()
            {
                for line in guard.drain_logs() {
                    out.push((slot.clone(), line));
                }
            }
        }
        out
    }
}
