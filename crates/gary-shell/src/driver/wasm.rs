//! Wasm Component slot lifecycle, budgeted non-recursive host-command execution, UI event
//! dispatch, async completions, and timers for [`ShellDriver`].

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use gary_core::{Event, VmId};
use gary_types::{
    AwakeMode, CapabilityName, Instant, SlotKey, SurfaceAddress, SurfaceName, Topic,
    TopicCapability,
};
use gary_wasm::{HostCommand, UiEvent, UiEventSink, WasmEngine, WasmPluginSlot};

use crate::driver::state::WakeSlot;
use crate::driver::wasm_async::WasmAsyncOutcome;
use crate::driver::{LoadedVm, ManifestBindings, ShellDriver, SlotRuntime};

const MAX_WASM_COMMANDS_PER_TURN: usize = 64;

fn push_wasm_ui_event(
    queue: &Rc<RefCell<Vec<(SlotKey, UiEvent)>>>,
    wake: &WakeSlot,
    slot: SlotKey,
    ev: UiEvent,
) {
    queue.borrow_mut().push((slot, ev));
    let cb = wake
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .cloned();
    if let Some(wake_cb) = cb {
        wake_cb();
    }
}

fn wants_power_awake(bindings: &ManifestBindings) -> bool {
    if bindings.allowed_uses.contains(&CapabilityName::Power) {
        return true;
    }
    let has_topic = |cap: CapabilityName| {
        TopicCapability::new(cap)
            .is_ok_and(|tc| bindings.subscribed_topics.contains(&Topic::Capability(tc)))
    };
    has_topic(CapabilityName::Focus) || has_topic(CapabilityName::Battery)
}

impl ShellDriver {
    /// Queues a Wasm UI event to be dispatched on the next flush/frame turn.
    pub fn enqueue_wasm_ui_event(&mut self, slot: SlotKey, ev: UiEvent) {
        push_wasm_ui_event(&self.wasm_ui_queue, &self.ui_wake, slot, ev);
    }

    pub(crate) fn wasm_event_sink(&self, slot: &SlotKey) -> UiEventSink {
        let queue = Rc::clone(&self.wasm_ui_queue);
        let slot_key = slot.clone();
        let wake = Arc::clone(&self.ui_wake);
        Rc::new(move |ev| push_wasm_ui_event(&queue, &wake, slot_key.clone(), ev))
    }

    pub(crate) fn clear_wasm_timers_for(&mut self, slot: &SlotKey) {
        self.wasm_timers.retain(|(owner, _), _| owner != slot);
    }

    pub(crate) fn consume_artwork_ready(&mut self) -> bool {
        if !self.artwork_ready.swap(false, Ordering::AcqRel) {
            return false;
        }
        let targets: Vec<SlotKey> = self
            .vms
            .iter()
            .filter_map(|(slot, loaded)| {
                let SlotRuntime::Wasm(w) = &loaded.runtime else {
                    return None;
                };
                w.try_borrow()
                    .ok()
                    .is_some_and(|g| g.now_playing_artwork().is_some())
                    .then(|| slot.clone())
            })
            .collect();
        let any = !targets.is_empty();
        for slot in targets {
            self.mark_slot_dirty(&slot);
        }
        any
    }

    fn fail_wasm_start(
        &mut self,
        now: Instant,
        slot: SlotKey,
        vm: VmId,
        desired: &ManifestBindings,
        reason: String,
        next: &mut VecDeque<Event>,
    ) {
        let keep_existing = self
            .vms
            .get(&slot)
            .is_some_and(|existing| existing.bindings == *desired);
        if !keep_existing {
            let evicted_vm = self.vms.get(&slot).map(|existing| existing.vm_id);
            self.evict_loaded_slot(now, &slot, next);
            if let Some(old_vm) = evicted_vm
                && old_vm != vm
            {
                next.push_back(Event::VmFailed {
                    slot: slot.clone(),
                    vm: old_vm,
                    reason: reason.clone(),
                });
            }
        }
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
                now,
                slot,
                vm_id,
                &desired,
                "plugin root directory not found".to_owned(),
                next,
            );
            return;
        };
        let wasm_path = root.join(&desired.entry_point);
        if self.wasm_engine.is_none() {
            let cache_dir = self.paths.wasm_cache_dir();
            let engine = match WasmEngine::with_cache_dir(Some(&cache_dir)) {
                Ok(engine) => Ok(engine),
                Err(err) => {
                    eprintln!("gary: wasm cache disabled ({}): {err}", cache_dir.display());
                    WasmEngine::new()
                }
            };
            match engine {
                Ok(engine) => self.wasm_engine = Some(engine),
                Err(err) => {
                    self.fail_wasm_start(now, slot, vm_id, &desired, err.to_string(), next);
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
            desired.subscribed_topics.clone(),
        ) {
            Ok(s) => s,
            Err(err) => {
                self.fail_wasm_start(now, slot, vm_id, &desired, err.to_string(), next);
                return;
            }
        };

        let clock_seed = self.last_clock.as_ref().or_else(|| self.feeds.last_clock());
        if let Err(err) = wasm_slot.seed_platform_topics(clock_seed) {
            self.fail_wasm_start(now, slot, vm_id, &desired, err.to_string(), next);
            return;
        }
        let boot_cmds = wasm_slot.drain_commands();
        self.clear_wasm_timers_for(&slot);
        self.wasm_async.purge_slot(&slot);
        let previous = self.vms.insert(
            slot.clone(),
            LoadedVm {
                vm_id,
                runtime: SlotRuntime::Wasm(Rc::new(RefCell::new(wasm_slot))),
                bindings: desired,
            },
        );
        if let Some(prev) = previous {
            if prev.runtime.is_wasm() {
                self.platform.stop_plugin_resources(&slot.to_string());
            }
            self.queue_clear_slot_hotkeys(&slot, next);
            self.release_slot_input_holds(&slot);
        }
        self.mark_slot_dirty(&slot);
        next.push_back(Event::VmLoaded {
            slot: slot.clone(),
            vm: vm_id,
        });
        if !boot_cmds.is_empty() {
            self.apply_wasm_commands(now, &slot, boot_cmds, next);
        }
    }

    pub(crate) fn invoke_wasm_slot_raw<T>(
        &mut self,
        now: Instant,
        slot: &SlotKey,
        label: &str,
        next: &mut VecDeque<Event>,
        f: impl FnOnce(&mut WasmPluginSlot) -> Result<T, gary_wasm::WasmError>,
    ) -> Option<(T, Vec<HostCommand>)> {
        let loaded = self.vms.get(slot)?;
        let loaded_vm_id = loaded.vm_id;
        let SlotRuntime::Wasm(w) = &loaded.runtime else {
            return None;
        };
        let w = Rc::clone(w);
        let outcome = {
            let Ok(mut guard) = w.try_borrow_mut() else {
                eprintln!("gary: wasm {label} ({slot}): re-entrant borrow skipped");
                return None;
            };
            match f(&mut guard) {
                Ok(val) => {
                    if guard.is_trapped() {
                        let _discard = guard.drain_commands();
                        Err("wasm slot entered trapped state".to_owned())
                    } else {
                        Ok((val, guard.drain_commands()))
                    }
                }
                Err(err) => {
                    let _discard = guard.drain_commands();
                    Err(err.to_string())
                }
            }
        };
        match outcome {
            Ok(pair) => Some(pair),
            Err(reason) => {
                eprintln!("gary: wasm {label} ({slot}): {reason}");
                self.evict_loaded_slot(now, slot, next);
                next.push_back(Event::VmFailed {
                    slot: slot.clone(),
                    vm: loaded_vm_id,
                    reason,
                });
                None
            }
        }
    }

    pub(crate) fn invoke_wasm_slot(
        &mut self,
        now: Instant,
        slot: &SlotKey,
        label: &str,
        next: &mut VecDeque<Event>,
        f: impl FnOnce(&mut WasmPluginSlot) -> Result<(), gary_wasm::WasmError>,
    ) -> bool {
        let Some(((), cmds)) = self.invoke_wasm_slot_raw(now, slot, label, next, f) else {
            return false;
        };
        if !cmds.is_empty() {
            self.apply_wasm_commands(now, slot, cmds, next);
        }
        true
    }

    pub(crate) fn invoke_wasm_slot_bool(
        &mut self,
        now: Instant,
        slot: &SlotKey,
        label: &str,
        next: &mut VecDeque<Event>,
        f: impl FnOnce(&mut WasmPluginSlot) -> Result<bool, gary_wasm::WasmError>,
    ) -> bool {
        let Some((handled, cmds)) = self.invoke_wasm_slot_raw(now, slot, label, next, f) else {
            return false;
        };
        if !cmds.is_empty() {
            self.apply_wasm_commands(now, slot, cmds, next);
        }
        handled
    }

    pub(crate) fn drain_wasm_render_failures(
        &mut self,
        now: Instant,
        queue: &mut VecDeque<Event>,
    ) -> bool {
        let failures = std::mem::take(&mut *self.wasm_render_failures.borrow_mut());
        if failures.is_empty() {
            return false;
        }
        let mut any = false;
        for (slot, vm_id, reason) in failures {
            if self.vms.get(&slot).is_some_and(|l| l.vm_id == vm_id) {
                eprintln!("gary: wasm render ({slot}): {reason}");
                self.evict_loaded_slot(now, &slot, queue);
                queue.push_back(Event::VmFailed {
                    slot,
                    vm: vm_id,
                    reason,
                });
                any = true;
            }
        }
        any
    }

    fn refresh_topic_now(&mut self, now: Instant, cap: CapabilityName, next: &mut VecDeque<Event>) {
        if let Ok(tc) = TopicCapability::new(cap) {
            let topic = Topic::Capability(tc);
            if let Some(payload) =
                self.feeds
                    .refresh_now(self.platform.as_ref(), &topic, now, self.last_wall)
            {
                next.push_back(Event::TopicPublished {
                    topic,
                    value: payload,
                });
            }
        }
    }

    pub(crate) fn release_awake_owner_if_gone(
        &mut self,
        now: Instant,
        plugin: &gary_types::PluginId,
        next: &mut VecDeque<Event>,
    ) {
        if self.has_plugin_vm(plugin) || self.awake_owner.as_ref() != Some(plugin) {
            return;
        }
        self.awake_owner = None;
        drop(self.platform.set_stay_awake(AwakeMode::Off));
        let mut work = VecDeque::new();
        let mut budget = MAX_WASM_COMMANDS_PER_TURN;
        self.broadcast_awake_mode_into(now, AwakeMode::Off, &mut work, next);
        self.run_wasm_command_queue(now, &mut work, &mut budget, next);
    }

    fn broadcast_awake_mode_into(
        &mut self,
        now: Instant,
        mode: AwakeMode,
        work: &mut VecDeque<(SlotKey, HostCommand)>,
        next: &mut VecDeque<Event>,
    ) {
        if self.last_broadcast_awake == mode {
            return;
        }
        self.last_broadcast_awake = mode;
        let targets: Vec<SlotKey> = self
            .vms
            .iter()
            .filter(|(_, loaded)| loaded.runtime.is_wasm() && wants_power_awake(&loaded.bindings))
            .map(|(key, _)| key.clone())
            .collect();
        for target in targets {
            if let Some(((), followups)) =
                self.invoke_wasm_slot_raw(now, &target, "power-awake", next, |w| {
                    w.deliver_awake_mode(mode)
                })
            {
                self.mark_slot_dirty(&target);
                for cmd in followups {
                    work.push_back((target.clone(), cmd));
                }
            }
        }
    }

    pub(crate) fn apply_wasm_commands(
        &mut self,
        now: Instant,
        slot: &SlotKey,
        commands: Vec<HostCommand>,
        next: &mut VecDeque<Event>,
    ) {
        let mut work: VecDeque<(SlotKey, HostCommand)> = commands
            .into_iter()
            .map(|cmd| (slot.clone(), cmd))
            .collect();
        let mut budget = MAX_WASM_COMMANDS_PER_TURN;
        self.run_wasm_command_queue(now, &mut work, &mut budget, next);
    }

    fn run_wasm_command_queue(
        &mut self,
        now: Instant,
        work: &mut VecDeque<(SlotKey, HostCommand)>,
        budget: &mut usize,
        next: &mut VecDeque<Event>,
    ) {
        while let Some((slot, cmd)) = work.pop_front() {
            if *budget == 0 {
                eprintln!(
                    "gary: wasm command budget ({MAX_WASM_COMMANDS_PER_TURN}) exceeded; dropping remaining commands"
                );
                work.clear();
                break;
            }
            *budget -= 1;
            let toggle = matches!(&cmd, HostCommand::SurfaceToggle(_));
            match cmd {
                HostCommand::SurfaceSummon(surface) | HostCommand::SurfaceToggle(surface) => {
                    if let Ok(surf) = SurfaceName::parse(&surface) {
                        let addr = SurfaceAddress::new(slot.plugin.clone(), surf);
                        self.handle_surface_request(now, &slot, addr, toggle, next);
                    }
                }
                HostCommand::SurfaceHide(surface) => {
                    if let Ok(surf) = SurfaceName::parse(&surface) {
                        let addr = SurfaceAddress::new(slot.plugin.clone(), surf);
                        next.push_back(Event::HideSurface { address: addr });
                    }
                }
                HostCommand::TimerAfter { token, delay_ms } => {
                    if token >= 1 && self.is_wasm_slot(&slot) {
                        let deadline = now.saturating_add(Duration::from_millis(delay_ms.max(1)));
                        self.wasm_timers.insert((slot, token), deadline);
                    }
                }
                HostCommand::TimerCancel(token) => {
                    self.wasm_timers.remove(&(slot, token));
                }
                HostCommand::PowerAwakeChanged(_mode) => {
                    let next_mode = self.platform.stay_awake_mode();
                    self.awake_owner = (next_mode != AwakeMode::Off).then(|| slot.plugin.clone());
                    self.broadcast_awake_mode_into(now, next_mode, work, next);
                }
                HostCommand::RefreshTopic(cap) => {
                    self.refresh_topic_now(now, cap, next);
                }
                HostCommand::WifiScan => {
                    if let Some(vm_id) = self.vms.get(&slot).map(|l| l.vm_id) {
                        let platform = Arc::clone(&self.platform);
                        self.wasm_async.run_wifi_scan(slot, vm_id, platform);
                    }
                }
                HostCommand::LoadAirplay => {
                    if let Some(vm_id) = self.vms.get(&slot).map(|l| l.vm_id) {
                        let platform = Arc::clone(&self.platform);
                        self.wasm_async.run_load_airplay(slot, vm_id, platform);
                    }
                }
                HostCommand::SelectAirplay(name) => {
                    if let Some(vm_id) = self.vms.get(&slot).map(|l| l.vm_id) {
                        let platform = Arc::clone(&self.platform);
                        self.wasm_async.run_action(
                            slot,
                            vm_id,
                            "select_airplay",
                            Some(CapabilityName::Audio),
                            move || platform.select_airplay(&name),
                        );
                    }
                }
                HostCommand::BluetoothConnect(address) => {
                    if let Some(vm_id) = self.vms.get(&slot).map(|l| l.vm_id) {
                        let platform = Arc::clone(&self.platform);
                        self.wasm_async.run_action(
                            slot,
                            vm_id,
                            "bluetooth_connect",
                            Some(CapabilityName::Bluetooth),
                            move || platform.bluetooth_connect(&address).map(|_| ()),
                        );
                    }
                }
                HostCommand::BluetoothDisconnect(address) => {
                    if let Some(vm_id) = self.vms.get(&slot).map(|l| l.vm_id) {
                        let platform = Arc::clone(&self.platform);
                        self.wasm_async.run_action(
                            slot,
                            vm_id,
                            "bluetooth_disconnect",
                            Some(CapabilityName::Bluetooth),
                            move || platform.bluetooth_disconnect(&address).map(|_| ()),
                        );
                    }
                }
                HostCommand::BluetoothPair(address) => {
                    if let Some(vm_id) = self.vms.get(&slot).map(|l| l.vm_id) {
                        let platform = Arc::clone(&self.platform);
                        self.wasm_async.run_action(
                            slot,
                            vm_id,
                            "bluetooth_pair",
                            Some(CapabilityName::Bluetooth),
                            move || platform.bluetooth_pair(&address).map(|_| ()),
                        );
                    }
                }
                HostCommand::WifiJoin { ssid, password } => {
                    if let Some(vm_id) = self.vms.get(&slot).map(|l| l.vm_id) {
                        let platform = Arc::clone(&self.platform);
                        self.wasm_async.run_action(
                            slot,
                            vm_id,
                            "wifi_join",
                            Some(CapabilityName::WiFi),
                            move || platform.wifi_join(&ssid, password.as_deref()).map(|_| ()),
                        );
                    }
                }
                HostCommand::WifiForget(ssid) => {
                    if let Some(vm_id) = self.vms.get(&slot).map(|l| l.vm_id) {
                        let platform = Arc::clone(&self.platform);
                        self.wasm_async.run_action(
                            slot,
                            vm_id,
                            "wifi_forget",
                            Some(CapabilityName::WiFi),
                            move || platform.wifi_forget(&ssid).map(|_| ()),
                        );
                    }
                }
                HostCommand::PowerExecute(action) => {
                    if let Some(vm_id) = self.vms.get(&slot).map(|l| l.vm_id) {
                        let platform = Arc::clone(&self.platform);
                        self.wasm_async
                            .run_action(slot, vm_id, "power_execute", None, move || {
                                platform.power_action(action)
                            });
                    }
                }
            }
        }
    }

    pub(crate) fn has_pending_wasm_async_topics(&self) -> bool {
        self.wasm_async.has_pending()
    }

    pub(crate) fn drain_wasm_async_topics(
        &mut self,
        now: Instant,
        queue: &mut VecDeque<Event>,
    ) -> bool {
        let items = self.wasm_async.drain();
        if items.is_empty() {
            return false;
        }
        for item in items {
            if !self
                .vms
                .get(&item.slot)
                .is_some_and(|loaded| loaded.vm_id == item.vm_id)
            {
                continue;
            }
            match item.outcome {
                WasmAsyncOutcome::WifiScan(res) => {
                    let delivered = self.invoke_wasm_slot(
                        now,
                        &item.slot,
                        "wifi scan",
                        queue,
                        |w| match &res {
                            Ok(list) => w.deliver_wifi_scan(Ok(list.as_slice())),
                            Err(err) => w.deliver_wifi_scan(Err(err.as_str())),
                        },
                    );
                    if delivered {
                        self.mark_slot_dirty(&item.slot);
                    }
                }
                WasmAsyncOutcome::AirplayTargets(res) => {
                    let delivered =
                        self.invoke_wasm_slot(now, &item.slot, "airplay targets", queue, |w| {
                            match &res {
                                Ok(list) => w.deliver_airplay_targets(Ok(list.as_slice())),
                                Err(err) => w.deliver_airplay_targets(Err(err.as_str())),
                            }
                        });
                    if delivered {
                        self.mark_slot_dirty(&item.slot);
                    }
                }
                WasmAsyncOutcome::ActionResult {
                    label,
                    refresh,
                    result,
                } => {
                    if let Err(err) = result {
                        eprintln!("gary: wasm {label} ({}): {err}", item.slot);
                    }
                    if let Some(cap) = refresh {
                        self.refresh_topic_now(now, cap, queue);
                    }
                }
            }
        }
        true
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
        let mut fired = 0usize;
        for (slot, token) in due {
            let Some(deadline) = self.wasm_timers.remove(&(slot.clone(), token)) else {
                continue;
            };
            if deadline > now {
                self.wasm_timers.insert((slot, token), deadline);
                continue;
            }
            let label = format!("timer #{token}");
            if self.invoke_wasm_slot(now, &slot, &label, queue, |w| w.on_timer(token)) {
                self.mark_slot_dirty(&slot);
            }
            fired += 1;
        }
        fired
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

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use gary_config::GaryPaths;
    use gary_types::platform::fake::{FakeMutation, FakePlatform};
    use gary_types::{DisplayId, DisplayInfo, Pid, Platform, PluginId, PluginKind, Rect, WallTime};

    use super::*;
    use crate::driver::ShellDriverConfig;

    static NEXT_UNIT_DIR: AtomicU64 = AtomicU64::new(1);

    fn temp_driver_with_probe(tag: &str) -> (PathBuf, Arc<FakePlatform>, ShellDriver, SlotKey) {
        let id = NEXT_UNIT_DIR.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("gary-wasm-unit-{}-{tag}-{id}", std::process::id()));
        let paths = GaryPaths::under_root(&root);
        let plugin_dir = paths.user_plugins_dir().join("user.unit");
        fs::create_dir_all(&plugin_dir).expect("mkdir plugin");
        let probe =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/wasm-probe/probe.wasm");
        assert!(probe.is_file(), "probe.wasm must exist");
        fs::copy(&probe, plugin_dir.join("probe.wasm")).expect("copy probe");
        fs::write(
            plugin_dir.join("manifest.json"),
            r#"{
                "schemaVersion": 2,
                "id": "user.unit",
                "kinds": ["menu"],
                "entryPoints": { "menu": "probe.wasm" },
                "surfaces": { "menu": ["main"] },
                "uses": ["power", "bluetooth", "audio", "wifi"],
                "keepLoaded": ["menu"]
            }"#,
        )
        .expect("write manifest");
        fs::write(paths.shell_config(), r#"{ "enabled": ["user.unit"] }"#).expect("write config");
        let fake = Arc::new(FakePlatform::new());
        let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
        let driver = ShellDriver::boot(ShellDriverConfig {
            platform,
            drives_system: false,
            paths,
            own_pid: Pid::new(4242).expect("pid"),
            displays: vec![DisplayInfo {
                id: DisplayId::parse("d0").expect("id"),
                index: 0,
                frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
                band: 38.0,
                notch: None,
                refresh_rate: 120,
            }],
        })
        .expect("boot driver");
        let slot = SlotKey::new(PluginId::parse("user.unit").expect("pid"), PluginKind::Menu);
        (root, fake, driver, slot)
    }

    #[test]
    fn wasm_command_queue_enforces_per_turn_budget_without_recursion() {
        let (root, _fake, mut driver, slot) = temp_driver_with_probe("budget");
        let mut next = VecDeque::new();
        let flood: Vec<HostCommand> = (1..=200u64)
            .map(|tok| HostCommand::TimerAfter {
                token: tok,
                delay_ms: 1_000,
            })
            .collect();
        driver.apply_wasm_commands(Instant::from_millis(10), &slot, flood, &mut next);
        assert_eq!(
            driver.wasm_timers.len(),
            MAX_WASM_COMMANDS_PER_TURN,
            "command queue must stop at MAX_WASM_COMMANDS_PER_TURN"
        );
        driver.check_invariants().expect("invariants");
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn artwork_ready_flag_marks_slots_with_artwork_dirty() {
        let (root, _fake, mut driver, slot) = temp_driver_with_probe("artwork");
        drop(driver.take_dirty_overlays());
        if let Some(loaded) = driver.vms.get(&slot)
            && let SlotRuntime::Wasm(w) = &loaded.runtime
        {
            w.borrow_mut()
                .set_now_playing_artwork(Some("data:image/png;base64,AA==".to_owned()));
        }
        driver.artwork_ready.store(true, Ordering::Release);
        assert!(driver.consume_artwork_ready());
        let dirty = driver.take_dirty_overlays();
        assert!(dirty.dirty_surfaces.contains(&slot));
        assert!(!driver.consume_artwork_ready());
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn runtime_trap_evicts_slot_releases_bt_holder_and_exhausts_restart_budget() {
        let (root, fake, mut driver, slot) = temp_driver_with_probe("trap");
        let expected_holder = slot.to_string();
        let mut now_ms = 100u64;

        for attempt in 0..5 {
            if driver.shell().slots().disabled_slots().contains(&slot) {
                break;
            }
            assert_eq!(driver.loaded_vm_count(), 1);
            drop(fake.take_mutations());
            let mut queue = VecDeque::new();
            let ok = driver.invoke_wasm_slot(
                Instant::from_millis(now_ms),
                &slot,
                "deliberate trap",
                &mut queue,
                |w| w.on_surface_opened("__gary_test_trap__"),
            );
            assert!(!ok, "trapping guest call must return false");
            driver.event_queue.extend(queue);
            driver.flush_capability_commands(Instant::from_millis(now_ms), WallTime::EPOCH);

            driver
                .check_invariants()
                .expect("invariants after runtime trap");
            assert_eq!(
                driver.loaded_vm_count(),
                0,
                "trapped slot must be evicted (attempt {attempt})"
            );
            let mutations = fake.take_mutations();
            assert!(
                mutations
                    .iter()
                    .any(|m| m == &FakeMutation::StopPluginResources(expected_holder.clone())),
                "trap eviction must release holder {expected_holder}: {mutations:?}"
            );

            if driver.shell().slots().disabled_slots().contains(&slot) {
                break;
            }
            now_ms += 1_500;
            let fired = driver.fire_due_timers(Instant::from_millis(now_ms), WallTime::EPOCH);
            assert!(fired >= 1, "restart timer must fire (attempt {attempt})");
            driver.check_invariants().expect("invariants after restart");
            now_ms += 100;
        }

        assert!(
            driver.shell().slots().disabled_slots().contains(&slot),
            "repeated traps must exhaust RestartBudget into Disabled"
        );
        assert!(
            !driver.toasts().is_empty(),
            "exhausting RestartBudget must emit a disable toast"
        );
        driver.check_invariants().expect("final invariants");
        drop(fs::remove_dir_all(&root));
    }

    #[test]
    fn same_tick_timer_cancel_skips_second_timer_in_same_fire_pass() {
        let (root, _fake, mut driver, slot) = temp_driver_with_probe("same-tick-cancel");
        let t0 = Instant::from_millis(50);
        let mut q = VecDeque::new();
        assert!(
            driver.invoke_wasm_slot_bool(t0, &slot, "media", &mut q, |w| {
                w.on_media_key(
                    gary_types::MediaKey::VolumeUp,
                    true,
                    gary_types::Modifiers::NONE,
                )
            })
        );
        driver.event_queue.extend(q);
        driver.flush_capability_commands(t0, WallTime::EPOCH);
        assert_eq!(driver.wasm_timers.len(), 1);
        let (&(_, tok1), &deadline) = driver.wasm_timers.iter().next().expect("armed timer");

        driver.wasm_timers.remove(&(slot.clone(), tok1));
        let mut q2 = VecDeque::new();
        let fired = driver.fire_due_wasm_timers(deadline, &mut q2);
        assert_eq!(fired, 0);

        driver.wasm_timers.insert(
            (slot.clone(), tok1),
            deadline.saturating_add(Duration::from_secs(5)),
        );
        let fired_future = driver.fire_due_wasm_timers(deadline, &mut q2);
        assert_eq!(fired_future, 0);
        assert!(driver.wasm_timers.contains_key(&(slot, tok1)));
        driver.check_invariants().expect("invariants");
        drop(fs::remove_dir_all(&root));
    }
}
