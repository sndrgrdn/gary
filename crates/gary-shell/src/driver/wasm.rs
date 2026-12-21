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

fn push_wasm_ui_event(
    queue: &Rc<RefCell<Vec<(SlotKey, UiEvent)>>>,
    wake: &Option<Arc<dyn Fn() + Send + Sync>>,
    slot: SlotKey,
    ev: UiEvent,
) {
    queue.borrow_mut().push((slot, ev));
    if let Some(cb) = wake {
        cb();
    }
}

impl ShellDriver {
    /// Installs a wake callback fired whenever a live Wasm UI control, artwork decode, or async
    /// host command produces work for the UI thread.
    pub fn set_ui_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        let cache = Rc::new(RefCell::new(gary_wasm::ArtworkCache::new(Arc::clone(
            &wake,
        ))));
        self.artwork_cache = Some(Rc::clone(&cache));
        self.headless.set_artwork_cache(Some(cache));
        self.ui_wake = Some(wake);
    }

    /// Queues a Wasm UI event to be dispatched on the next flush/frame turn.
    pub fn enqueue_wasm_ui_event(&mut self, slot: SlotKey, ev: UiEvent) {
        push_wasm_ui_event(&self.wasm_ui_queue, &self.ui_wake, slot, ev);
    }

    pub(crate) fn wasm_event_sink(&self, slot: &SlotKey) -> UiEventSink {
        let queue = Rc::clone(&self.wasm_ui_queue);
        let slot_key = slot.clone();
        let wake = self.ui_wake.clone();
        Rc::new(move |ev| push_wasm_ui_event(&queue, &wake, slot_key.clone(), ev))
    }

    pub(crate) fn clear_wasm_timers_for(&mut self, slot: &SlotKey) {
        self.wasm_timers.retain(|(owner, _), _| owner != slot);
    }

    fn fail_wasm_start(
        &mut self,
        slot: SlotKey,
        vm: VmId,
        reason: String,
        next: &mut VecDeque<Event>,
    ) {
        self.evict_loaded_slot(&slot, next);
        next.push_back(Event::VmFailed { slot, vm, reason });
    }

    pub(crate) fn start_wasm_slot(
        &mut self,
        now: Instant,
        slot: SlotKey,
        vm_id: VmId,
        desired: ManifestBindings,
        next: &mut VecDeque<Event>,
    ) {
        let Some(root) = self.plugin_roots.get(&slot.plugin).cloned() else {
            self.fail_wasm_start(
                slot,
                vm_id,
                "plugin root directory not found".to_owned(),
                next,
            );
            return;
        };
        let wasm_path = root.join(&desired.entry_point);
        if self.wasm_engine.is_none() {
            let cache_dir = self.paths.config_dir.join("cache/wasm");
            match WasmEngine::with_cache_dir(Some(&cache_dir)) {
                Ok(engine) => self.wasm_engine = Some(engine),
                Err(err) => {
                    self.fail_wasm_start(slot, vm_id, err.to_string(), next);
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
                self.fail_wasm_start(slot, vm_id, err.to_string(), next);
                return;
            }
        };

        wasm_slot.set_awake_mode(self.awake_mode);
        if let Err(err) = wasm_slot.seed_platform_topics(None) {
            self.fail_wasm_start(slot, vm_id, err.to_string(), next);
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
            self.apply_wasm_commands(now, &slot, boot_cmds, next);
        }
        self.mark_slot_dirty(&slot);
        next.push_back(Event::VmLoaded { slot, vm: vm_id });
    }

    pub(crate) fn invoke_wasm_slot(
        &mut self,
        now: Instant,
        slot: &SlotKey,
        label: &str,
        next: &mut VecDeque<Event>,
        f: impl FnOnce(&mut WasmPluginSlot) -> Result<(), gary_wasm::WasmError>,
    ) -> bool {
        let Some(loaded) = self.vms.get(slot) else {
            return false;
        };
        let SlotRuntime::Wasm(w) = &loaded.runtime else {
            return false;
        };
        let w = Rc::clone(w);
        let cmds = {
            let mut guard = w.borrow_mut();
            match f(&mut guard) {
                Ok(()) => guard.drain_commands(),
                Err(err) => {
                    eprintln!("gary: wasm {label} ({slot}): {err}");
                    Vec::new()
                }
            }
        };
        if !cmds.is_empty() {
            self.apply_wasm_commands(now, slot, cmds, next);
        }
        true
    }

    pub(crate) fn apply_wasm_commands(
        &mut self,
        now: Instant,
        slot: &SlotKey,
        commands: Vec<HostCommand>,
        next: &mut VecDeque<Event>,
    ) {
        for cmd in commands {
            let toggle = matches!(&cmd, HostCommand::ScreenToggle(_));
            match cmd {
                HostCommand::ScreenSummon(surface) | HostCommand::ScreenToggle(surface) => {
                    if let Ok(surf) = SurfaceName::parse(&surface) {
                        let addr = SurfaceAddress::new(slot.plugin.clone(), surf);
                        self.handle_surface_request(now, slot, addr, toggle, next);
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
                HostCommand::PowerAwakeChanged(mode) => {
                    self.awake_mode = mode;
                    let update =
                        gary_wasm::TopicUpdate::PowerAwake(gary_wasm::awake_mode_to_wit(mode));
                    let targets: Vec<SlotKey> = self
                        .vms
                        .iter()
                        .filter(|(_, loaded)| loaded.runtime.is_wasm())
                        .map(|(key, _)| key.clone())
                        .collect();
                    for target in targets {
                        if self.invoke_wasm_slot(now, &target, "power-awake", next, |w| {
                            w.set_awake_mode(mode);
                            w.on_topic(&update)
                        }) {
                            self.mark_slot_dirty(&target);
                        }
                    }
                }
                HostCommand::WifiScan => {
                    self.start_wifi_scan(slot.clone());
                }
            }
        }
    }

    pub(crate) fn has_pending_wasm_async_topics(&self) -> bool {
        self.wasm_async_topics
            .lock()
            .is_ok_and(|queue| !queue.is_empty())
    }

    pub(crate) fn drain_wasm_async_topics(
        &mut self,
        now: Instant,
        queue: &mut VecDeque<Event>,
    ) -> bool {
        let items = {
            let Ok(mut guard) = self.wasm_async_topics.lock() else {
                return false;
            };
            std::mem::take(&mut *guard)
        };
        if items.is_empty() {
            return false;
        }
        for (slot, update) in items {
            if self.invoke_wasm_slot(now, &slot, "async topic", queue, |w| w.on_topic(&update)) {
                self.mark_slot_dirty(&slot);
            }
        }
        true
    }

    fn start_wifi_scan(&self, slot: SlotKey) {
        let first_waiter = {
            let Ok(mut waiters) = self.wifi_scan_waiters.lock() else {
                return;
            };
            let was_empty = waiters.is_empty();
            if !waiters.contains(&slot) {
                waiters.push(slot);
            }
            was_empty
        };
        if !first_waiter {
            return;
        }
        let platform = Arc::clone(&self.platform);
        let out_queue = Arc::clone(&self.wasm_async_topics);
        let waiters = Arc::clone(&self.wifi_scan_waiters);
        let wake = self.ui_wake.clone();
        let out_err_queue = Arc::clone(&self.wasm_async_topics);
        let err_waiters = Arc::clone(&self.wifi_scan_waiters);
        let err_wake = self.ui_wake.clone();
        if let Err(err) = std::thread::Builder::new()
            .name("gary-wifi-scan".to_owned())
            .spawn(move || {
                let result = platform.wifi_scan().map(|list| {
                    list.into_iter()
                        .map(gary_wasm::wifi_network_to_wit)
                        .collect::<Vec<_>>()
                });
                let drained = match waiters.lock() {
                    Ok(mut guard) => std::mem::take(&mut *guard),
                    Err(_) => return,
                };
                if let Ok(mut out) = out_queue.lock() {
                    for target in drained {
                        out.push((target, gary_wasm::TopicUpdate::WifiScan(result.clone())));
                    }
                }
                if let Some(cb) = wake {
                    cb();
                }
            })
        {
            let drained = match err_waiters.lock() {
                Ok(mut guard) => std::mem::take(&mut *guard),
                Err(_) => return,
            };
            let msg = format!("wifi scan thread failed: {err}");
            if let Ok(mut out) = out_err_queue.lock() {
                for target in drained {
                    out.push((target, gary_wasm::TopicUpdate::WifiScan(Err(msg.clone()))));
                }
            }
            if let Some(cb) = err_wake {
                cb();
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
            if self.invoke_wasm_slot(now, &slot, "ui event", queue, |w| w.on_ui_event(ev)) {
                self.mark_slot_dirty(&slot);
            }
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
            let label = format!("timer #{token}");
            if self.invoke_wasm_slot(now, &slot, &label, queue, |w| w.on_timer(token)) {
                self.mark_slot_dirty(&slot);
            }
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
