//! Native `GaryPlugin` effect execution, topic seeding, UI event dispatch, async completion
//! delivery, and timer scheduling for [`ShellDriver`].

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gary_core::Event;
use gary_plugin_sdk::{HostEffect, RequestId, RuntimeError, SurfaceEvent, TopicPayload, UiEvent};
use gary_types::{
    AwakeMode, CapabilityName, DisplayId, Instant, Platform, SlotKey, SurfaceAddress, SurfaceName,
    Topic, TopicCapability,
};

use crate::driver::state::{SlotRuntime, WakeSlot, fire_wake};
use crate::driver::{ManifestBindings, ShellDriver};

const MAX_EFFECTS_PER_TURN: usize = 64;
const MAX_PLUGIN_TIMERS: usize = 256;

fn push_ui_event(
    queue: &Rc<RefCell<Vec<(SlotKey, UiEvent)>>>,
    wake: &WakeSlot,
    slot: SlotKey,
    ev: UiEvent,
) {
    queue.borrow_mut().push((slot, ev));
    fire_wake(wake);
}

fn sample_initial_topic(
    platform: &dyn Platform,
    topic: &Topic,
    clock_seed: Option<&gary_types::topic_payload::ClockSnapshot>,
) -> Option<TopicPayload> {
    let Topic::Capability(tc) = topic else {
        return None;
    };
    match tc.get() {
        CapabilityName::Clock => clock_seed.cloned().map(TopicPayload::Clock),
        CapabilityName::Audio => Some(TopicPayload::Audio(Arc::new(platform.audio_snapshot()))),
        CapabilityName::Battery => {
            Some(TopicPayload::Battery(Arc::new(platform.battery_snapshot())))
        }
        CapabilityName::Bluetooth => Some(TopicPayload::Bluetooth(Arc::new(
            platform.bluetooth_snapshot(),
        ))),
        CapabilityName::Brightness => Some(TopicPayload::Brightness(Arc::new(
            platform.brightness_snapshot(),
        ))),
        CapabilityName::Focus => Some(TopicPayload::Focus(Arc::new(platform.focus_snapshot()))),
        CapabilityName::NowPlaying => Some(TopicPayload::NowPlaying(Arc::new(
            platform.now_playing_snapshot(),
        ))),
        CapabilityName::WiFi => Some(TopicPayload::Wifi(Arc::new(platform.wifi_snapshot()))),
        _ => None,
    }
}

impl ShellDriver {
    /// Queues a native plugin UI event to be dispatched on the next flush/frame turn.
    pub fn enqueue_ui_event(&mut self, slot: SlotKey, ev: UiEvent) {
        push_ui_event(&self.ui_event_queue, &self.ui_wake, slot, ev);
    }

    pub(crate) fn ui_event_sink(&self, slot: &SlotKey) -> crate::ui_lower::UiEventSink {
        let queue = Rc::clone(&self.ui_event_queue);
        let slot_key = slot.clone();
        let wake = Arc::clone(&self.ui_wake);
        Rc::new(move |ev| push_ui_event(&queue, &wake, slot_key.clone(), ev))
    }

    pub(crate) fn clear_plugin_timers_for(&mut self, slot: &SlotKey) {
        self.plugin_timers.retain(|(owner, _), _| owner != slot);
        if let Ok(mut queue) = self.ui_event_queue.try_borrow_mut() {
            queue.retain(|(owner, _)| owner != slot);
        }
    }

    pub(crate) fn record_plugin_log(&mut self, slot: &SlotKey, level: &'static str, msg: String) {
        self.plugin_logs.push((slot.clone(), level, msg));
    }

    pub(crate) fn seed_native_slot(
        &mut self,
        runtime: &SlotRuntime,
        bindings: &ManifestBindings,
    ) -> Result<Vec<HostEffect>, RuntimeError> {
        let mut effects = runtime.take_initial_effects();
        let clock_seed = self.last_clock.as_ref().or_else(|| self.feeds.last_clock());
        for topic in &bindings.subscribed_topics {
            let Some(payload) = sample_initial_topic(self.platform.as_ref(), topic, clock_seed)
            else {
                continue;
            };
            if let TopicPayload::NowPlaying(ref snap) = payload {
                self.last_artwork_url = snap.artwork.clone();
            }
            match runtime.dispatch(|s| s.dispatch_topic(payload)) {
                Ok(mut more) => effects.append(&mut more),
                Err(Some(err)) => return Err(err),
                Err(None) => {}
            }
        }
        Ok(effects)
    }

    pub(crate) fn consume_artwork_ready(&mut self) -> bool {
        if !self.artwork_ready.swap(false, Ordering::AcqRel) {
            return false;
        }
        let Some(now_playing_topic) =
            TopicCapability::try_new(CapabilityName::NowPlaying).map(Topic::Capability)
        else {
            return false;
        };
        let targets: Vec<SlotKey> = self
            .vms
            .iter()
            .filter(|(_, loaded)| {
                loaded
                    .bindings
                    .subscribed_topics
                    .contains(&now_playing_topic)
            })
            .map(|(slot, _)| slot.clone())
            .collect();
        let any = !targets.is_empty();
        for slot in targets {
            self.mark_slot_dirty(&slot);
        }
        any
    }

    pub(crate) fn invoke_native_slot(
        &mut self,
        now: Instant,
        slot: &SlotKey,
        label: &str,
        next: &mut VecDeque<Event>,
        f: impl FnOnce(&SlotRuntime) -> Result<Vec<HostEffect>, Option<RuntimeError>>,
    ) -> bool {
        let Some((vm_id, runtime)) = self.vms.get(slot).map(|l| (l.vm_id, l.runtime.clone()))
        else {
            return false;
        };
        match f(&runtime) {
            Ok(effects) => {
                self.mark_slot_dirty(slot);
                if !effects.is_empty() {
                    self.apply_native_effects(now, slot, effects, next);
                }
                true
            }
            Err(Some(err)) => {
                let reason = err.to_string();
                eprintln!("gary: plugin {label} ({slot}): {reason}");
                self.evict_loaded_slot(now, slot, next);
                next.push_back(Event::VmFailed {
                    slot: slot.clone(),
                    vm: vm_id,
                    reason,
                });
                false
            }
            Err(None) => {
                eprintln!("gary: plugin {label} ({slot}): re-entrant borrow skipped");
                false
            }
        }
    }

    pub(crate) fn drain_render_failures(
        &mut self,
        now: Instant,
        queue: &mut VecDeque<Event>,
    ) -> bool {
        let failures = std::mem::take(&mut *self.render_failures.borrow_mut());
        if failures.is_empty() {
            return false;
        }
        let mut any = false;
        for (slot, vm_id, reason) in failures {
            if self.vms.get(&slot).is_some_and(|l| l.vm_id == vm_id) {
                eprintln!("gary: plugin render ({slot}): {reason}");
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
        if let Some(tc) = TopicCapability::try_new(cap) {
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
        self.last_broadcast_awake = AwakeMode::Off;
        let _ = (now, next);
    }

    fn spawn_native_action(
        &mut self,
        slot: SlotKey,
        id: RequestId,
        label: &'static str,
        refresh: Option<CapabilityName>,
        task: impl FnOnce(Arc<dyn Platform>) -> Result<(), String> + Send + 'static,
    ) {
        if let Some(vm_id) = self.vms.get(&slot).map(|l| l.vm_id) {
            let platform = Arc::clone(&self.platform);
            self.native_async
                .run_action(slot, vm_id, id, label, refresh, move || task(platform));
        }
    }

    pub(crate) fn apply_native_effects(
        &mut self,
        now: Instant,
        slot: &SlotKey,
        effects: Vec<HostEffect>,
        next: &mut VecDeque<Event>,
    ) {
        if effects.len() > MAX_EFFECTS_PER_TURN {
            let reason = format!(
                "plugin effect budget ({MAX_EFFECTS_PER_TURN}) exceeded ({} effects); refusing to drop effects",
                effects.len()
            );
            self.fail_native_slot(now, slot, reason, next);
            return;
        }
        let mut work: VecDeque<(SlotKey, HostEffect)> = effects
            .into_iter()
            .map(|effect| (slot.clone(), effect))
            .collect();
        let mut budget = MAX_EFFECTS_PER_TURN;
        self.run_effect_queue(now, &mut work, &mut budget, next);
    }

    fn fail_native_slot(
        &mut self,
        now: Instant,
        slot: &SlotKey,
        reason: String,
        next: &mut VecDeque<Event>,
    ) {
        eprintln!("gary: {reason} ({slot})");
        if let Some(vm_id) = self.vms.get(slot).map(|l| l.vm_id) {
            self.evict_loaded_slot(now, slot, next);
            next.push_back(Event::VmFailed {
                slot: slot.clone(),
                vm: vm_id,
                reason,
            });
        }
    }

    fn run_effect_queue(
        &mut self,
        now: Instant,
        work: &mut VecDeque<(SlotKey, HostEffect)>,
        budget: &mut usize,
        next: &mut VecDeque<Event>,
    ) {
        let mut reloaded_disk = false;
        while let Some((slot, effect)) = work.pop_front() {
            if !self.vms.contains_key(&slot) {
                continue;
            }
            if *budget == 0 {
                let mut affected = vec![slot];
                for (other, _) in work.drain(..) {
                    if !affected.contains(&other) {
                        affected.push(other);
                    }
                }
                for dropped_slot in affected {
                    let reason = format!(
                        "plugin effect budget ({MAX_EFFECTS_PER_TURN}) exceeded; refusing to drop effects"
                    );
                    self.fail_native_slot(now, &dropped_slot, reason, next);
                }
                break;
            }
            *budget -= 1;
            let toggle = matches!(&effect, HostEffect::SurfaceToggle(_));
            match effect {
                HostEffect::SurfaceSummon(surface) | HostEffect::SurfaceToggle(surface) => {
                    if let Ok(surf) = SurfaceName::parse(surface.as_str()) {
                        let addr = SurfaceAddress::new(slot.plugin.clone(), surf);
                        self.handle_surface_request(now, &slot, addr, toggle, next);
                    }
                }
                HostEffect::SurfaceHide(surface) => {
                    if let Ok(surf) = SurfaceName::parse(surface.as_str()) {
                        let addr = SurfaceAddress::new(slot.plugin.clone(), surf);
                        next.push_back(Event::HideSurface { address: addr });
                    }
                }
                HostEffect::TimerSet { token, delay } => {
                    let key = (slot.clone(), token);
                    if token == 0 {
                        continue;
                    }
                    if !self.plugin_timers.contains_key(&key)
                        && self.plugin_timers.len() >= MAX_PLUGIN_TIMERS
                    {
                        let reason = format!(
                            "plugin timer table full ({MAX_PLUGIN_TIMERS}); refusing to drop timer #{token}"
                        );
                        self.fail_native_slot(now, &slot, reason, next);
                        work.retain(|(owner, _)| owner != &slot);
                        continue;
                    }
                    let deadline = now.saturating_add(Duration::from_millis(delay.value()));
                    self.plugin_timers.insert(key, deadline);
                }
                HostEffect::TimerCancel(token) => {
                    self.plugin_timers.remove(&(slot, token));
                }
                HostEffect::AudioSetVolume { volume, scope } => {
                    let _ok = self.platform.set_audio_volume(scope, volume.value());
                    self.refresh_topic_now(now, CapabilityName::Audio, next);
                }
                HostEffect::AudioSetMuted { muted, scope } => {
                    let _ok = self.platform.set_audio_muted(scope, muted);
                    self.refresh_topic_now(now, CapabilityName::Audio, next);
                }
                HostEffect::AudioSetDefaultDevice { id, scope } => {
                    let _ok = self.platform.set_default_audio_device(scope, &id);
                    self.refresh_topic_now(now, CapabilityName::Audio, next);
                }
                HostEffect::AudioLoadAirplay(id) => {
                    if let Some(vm_id) = self.vms.get(&slot).map(|l| l.vm_id) {
                        let platform = Arc::clone(&self.platform);
                        self.native_async
                            .run_load_airplay(slot, vm_id, id, platform);
                    }
                }
                HostEffect::AudioSelectAirplay { id, name } => {
                    self.spawn_native_action(
                        slot,
                        id,
                        "select_airplay",
                        Some(CapabilityName::Audio),
                        move |platform| platform.select_airplay(&name),
                    );
                }
                HostEffect::BrightnessSet { level, display } => {
                    let disp_id = display.as_deref().and_then(|d| DisplayId::parse(d).ok());
                    let _ok = self
                        .platform
                        .set_brightness(disp_id.as_ref(), level.value());
                    self.refresh_topic_now(now, CapabilityName::Brightness, next);
                }
                HostEffect::BluetoothSetPower(enabled) => {
                    let _ok = self.platform.set_bluetooth_power(enabled);
                    self.refresh_topic_now(now, CapabilityName::Bluetooth, next);
                }
                HostEffect::BluetoothDiscover(enabled) => {
                    if let Err(err) = self.platform.bluetooth_discover(&slot.to_string(), enabled) {
                        self.record_plugin_log(&slot, "warn", format!("bluetooth discover: {err}"));
                    }
                    self.refresh_topic_now(now, CapabilityName::Bluetooth, next);
                }
                HostEffect::BluetoothConnect { id, address } => {
                    self.spawn_native_action(
                        slot,
                        id,
                        "bluetooth_connect",
                        Some(CapabilityName::Bluetooth),
                        move |platform| platform.bluetooth_connect(&address).map(|_| ()),
                    );
                }
                HostEffect::BluetoothDisconnect { id, address } => {
                    self.spawn_native_action(
                        slot,
                        id,
                        "bluetooth_disconnect",
                        Some(CapabilityName::Bluetooth),
                        move |platform| platform.bluetooth_disconnect(&address).map(|_| ()),
                    );
                }
                HostEffect::BluetoothPair { id, address } => {
                    self.spawn_native_action(
                        slot,
                        id,
                        "bluetooth_pair",
                        Some(CapabilityName::Bluetooth),
                        move |platform| platform.bluetooth_pair(&address).map(|_| ()),
                    );
                }
                HostEffect::BluetoothRequestAccess => {
                    if let Err(err) = self.platform.bluetooth_request_access() {
                        self.record_plugin_log(
                            &slot,
                            "warn",
                            format!("bluetooth request access: {err}"),
                        );
                    }
                    self.refresh_topic_now(now, CapabilityName::Bluetooth, next);
                }
                HostEffect::NowPlayingControl(cmd) => {
                    let _ok = self.platform.send_media_command(cmd);
                    self.refresh_topic_now(now, CapabilityName::NowPlaying, next);
                }
                HostEffect::NowPlayingSeek(secs) => {
                    let _ok = self.platform.seek_media(secs.value());
                    self.refresh_topic_now(now, CapabilityName::NowPlaying, next);
                }
                HostEffect::WifiSetPower(enabled) => {
                    if let Err(err) = self.platform.wifi_set_power(enabled) {
                        self.record_plugin_log(&slot, "warn", format!("wifi power: {err}"));
                    }
                    self.refresh_topic_now(now, CapabilityName::WiFi, next);
                }
                HostEffect::WifiScan(id) => {
                    if let Some(vm_id) = self.vms.get(&slot).map(|l| l.vm_id) {
                        let platform = Arc::clone(&self.platform);
                        self.native_async.run_wifi_scan(slot, vm_id, id, platform);
                    }
                }
                HostEffect::WifiJoin { id, ssid, password } => {
                    self.spawn_native_action(
                        slot,
                        id,
                        "wifi_join",
                        Some(CapabilityName::WiFi),
                        move |platform| platform.wifi_join(&ssid, password.as_deref()).map(|_| ()),
                    );
                }
                HostEffect::WifiForget { id, ssid } => {
                    self.spawn_native_action(
                        slot,
                        id,
                        "wifi_forget",
                        Some(CapabilityName::WiFi),
                        move |platform| platform.wifi_forget(&ssid).map(|_| ()),
                    );
                }
                HostEffect::WifiRequestLocation => {
                    if let Err(err) = self.platform.wifi_request_location() {
                        self.record_plugin_log(&slot, "warn", format!("wifi location: {err}"));
                    }
                    self.refresh_topic_now(now, CapabilityName::WiFi, next);
                }
                HostEffect::PowerSetAwake(mode) => {
                    if let Err(err) = self.platform.set_stay_awake(mode) {
                        self.record_plugin_log(&slot, "warn", format!("stay awake: {err}"));
                    }
                    let next_mode = self.platform.stay_awake_mode();
                    self.awake_owner = (next_mode != AwakeMode::Off).then(|| slot.plugin.clone());
                    self.last_broadcast_awake = next_mode;
                }
                HostEffect::PowerExecute(action) => {
                    if let Err(err) = self.platform.power_action(action) {
                        self.record_plugin_log(&slot, "error", format!("power {action:?}: {err}"));
                    }
                }
                HostEffect::LogInfo(msg) => self.record_plugin_log(&slot, "info", msg),
                HostEffect::LogWarn(msg) => self.record_plugin_log(&slot, "warn", msg),
                HostEffect::LogError(msg) => self.record_plugin_log(&slot, "error", msg),
                HostEffect::ReloadConfig => {
                    if reloaded_disk {
                        continue;
                    }
                    match self.enqueue_disk_reload(next, true) {
                        Ok(()) => reloaded_disk = true,
                        Err(err) => {
                            self.record_plugin_log(&slot, "error", format!("reload config: {err}"));
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn has_pending_async_completions(&self) -> bool {
        self.native_async.has_pending()
    }

    pub(crate) fn drain_async_completions(
        &mut self,
        now: Instant,
        queue: &mut VecDeque<Event>,
    ) -> bool {
        let items = self.native_async.drain();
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
            let id = item.id;
            let result = item.result;
            let refresh = item.refresh;
            let label = format!("async {id}");
            let _ = self.invoke_native_slot(now, &item.slot, &label, queue, |rt| {
                rt.dispatch(|s| s.dispatch_async(id, result))
            });
            if let Some(cap) = refresh {
                self.refresh_topic_now(now, cap, queue);
            }
        }
        true
    }

    pub(crate) fn drain_ui_events(&mut self, now: Instant, queue: &mut VecDeque<Event>) -> bool {
        let events = std::mem::take(&mut *self.ui_event_queue.borrow_mut());
        if events.is_empty() {
            return false;
        }
        for (slot, ev) in events {
            let _ = self.invoke_native_slot(now, &slot, "ui event", queue, |rt| {
                rt.dispatch(|s| s.dispatch_ui_event(ev))
            });
        }
        true
    }

    pub(crate) fn fire_due_plugin_timers(
        &mut self,
        now: Instant,
        queue: &mut VecDeque<Event>,
    ) -> usize {
        let due: Vec<(SlotKey, u64)> = self
            .plugin_timers
            .iter()
            .filter(|(_, deadline)| **deadline <= now)
            .map(|(k, _)| k.clone())
            .collect();
        let mut fired = 0usize;
        for (slot, token) in due {
            let Some(deadline) = self.plugin_timers.remove(&(slot.clone(), token)) else {
                continue;
            };
            if deadline > now {
                self.plugin_timers.insert((slot, token), deadline);
                continue;
            }
            let label = format!("timer #{token}");
            let _ = self.invoke_native_slot(now, &slot, &label, queue, |rt| {
                rt.dispatch(|s| s.dispatch_timer(token))
            });
            fired += 1;
        }
        fired
    }

    pub(crate) fn notify_surface_event(
        &mut self,
        now: Instant,
        slot: &SlotKey,
        ev: SurfaceEvent,
        label: &str,
        next: &mut VecDeque<Event>,
    ) {
        let _ = self.invoke_native_slot(now, slot, label, next, |rt| {
            rt.dispatch(|s| s.dispatch_surface(ev))
        });
        let bar_slot = SlotKey::new(slot.plugin.clone(), gary_types::PluginKind::BarWidget);
        if bar_slot != *slot && self.vms.contains_key(&bar_slot) {
            let bar_label = format!("{label} (bar)");
            let _ = self.invoke_native_slot(now, &bar_slot, &bar_label, next, |rt| {
                rt.dispatch(|s| s.dispatch_surface(ev))
            });
        }
    }

    pub(crate) fn drain_plugin_logs_for_disk(&mut self) -> Vec<(SlotKey, &'static str, String)> {
        std::mem::take(&mut self.plugin_logs)
    }
}
