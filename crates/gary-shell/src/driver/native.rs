//! Native `GaryPlugin` lifecycle, effect execution, topic seeding, UI event dispatch, async
//! completion delivery, and timer scheduling for [`ShellDriver`].

use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gary_core::Event;
use gary_plugin_sdk::{HostEffect, RequestId, RuntimeError, SurfaceEvent, TopicPayload, UiEvent};
use gary_types::{
    AwakeMode, CapabilityName, DisplayId, Instant, Platform, PluginId, SurfaceAddress, SurfaceName,
    Topic, TopicCapability,
};

use crate::driver::ShellDriver;
use crate::driver::state::{SlotRuntime, WakeSlot, fire_wake};

fn push_ui_event(
    queue: &Rc<RefCell<Vec<(PluginId, UiEvent)>>>,
    wake: &WakeSlot,
    plugin: PluginId,
    ev: UiEvent,
) {
    queue.borrow_mut().push((plugin, ev));
    fire_wake(wake);
}

fn sample_initial_topic(
    platform: &dyn Platform,
    topic: &Topic,
    clock_seed: Option<&gary_types::topic_payload::ClockSnapshot>,
    last_wm: Option<&Arc<gary_types::WmSnapshot>>,
    last_weather: Option<&Arc<gary_types::WeatherSnapshot>>,
    last_agents: Option<&Arc<gary_types::AgentsSnapshot>>,
) -> Option<TopicPayload> {
    let Topic::Capability(tc) = topic else {
        return None;
    };
    match tc.get() {
        CapabilityName::Agents => last_agents.cloned().map(TopicPayload::Agents),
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
        CapabilityName::Calendar => Some(TopicPayload::Calendar(Arc::new(
            platform.calendar_snapshot(),
        ))),
        CapabilityName::Focus => Some(TopicPayload::Focus(Arc::new(platform.focus_snapshot()))),
        CapabilityName::NowPlaying => Some(TopicPayload::NowPlaying(Arc::new(
            platform.now_playing_snapshot(),
        ))),
        CapabilityName::Power => Some(TopicPayload::Power(platform.stay_awake_mode())),
        CapabilityName::Weather => last_weather.cloned().map(TopicPayload::Weather),
        CapabilityName::WiFi => Some(TopicPayload::Wifi(Arc::new(platform.wifi_snapshot()))),
        CapabilityName::Wm => last_wm.cloned().map(TopicPayload::Wm),
        _ => None,
    }
}

impl ShellDriver {
    /// Instantiates newly enabled plugins once and tears down disabled ones.
    pub(crate) fn sync_active_plugins(&mut self, now: Instant, next: &mut VecDeque<Event>) {
        let wanted: BTreeSet<PluginId> = self.shell.active_plugins().clone();
        let removed: Vec<PluginId> = self
            .plugins
            .keys()
            .filter(|id| !wanted.contains(*id))
            .cloned()
            .collect();
        for plugin in removed {
            if let Some(runtime) = self.plugins.remove(&plugin) {
                runtime.clear_hovered_marquees();
            }
            self.headless.evict_plugin(&plugin);
            self.plugin_timers.retain(|(owner, _), _| owner != &plugin);
            if let Ok(mut queue) = self.ui_event_queue.try_borrow_mut() {
                queue.retain(|(owner, _)| owner != &plugin);
            }
            self.platform.stop_plugin_resources(plugin.as_str());
            if self.awake_owner.as_ref() == Some(&plugin) {
                self.awake_owner = None;
                drop(self.platform.set_stay_awake(AwakeMode::Off));
                self.publish_awake_if_changed(self.platform.stay_awake_mode(), next);
            }
            self.mark_bar_dirty();
        }

        let added: Vec<PluginId> = wanted
            .into_iter()
            .filter(|id| !self.plugins.contains_key(id))
            .collect();
        for plugin in added {
            let Some(builtin) = self.builtins.iter().rev().find(|b| b.manifest.id == plugin) else {
                continue;
            };
            let instantiate = builtin.instantiate;
            let dyn_slot = match instantiate() {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("gary: plugin init ({plugin}): {err}");
                    continue;
                }
            };
            let runtime = SlotRuntime::new(dyn_slot).with_event_sink(self.ui_event_sink(&plugin));
            let topics = self
                .shell
                .catalog()
                .get(&plugin)
                .map(|m| m.subscribes.clone())
                .unwrap_or_default();
            let boot_effects = match self.seed_native_plugin(&runtime, &topics, next) {
                Ok(effects) => effects,
                Err(err) => {
                    eprintln!("gary: plugin seed ({plugin}): {err}");
                    continue;
                }
            };
            self.plugins.insert(plugin.clone(), runtime);
            self.mark_plugin_dirty(&plugin);
            if !boot_effects.is_empty() {
                self.apply_native_effects(now, &plugin, boot_effects, next);
            }
        }
    }

    /// Queues a native plugin UI event to be dispatched on the next flush/frame turn.
    pub fn enqueue_ui_event(&mut self, plugin: PluginId, ev: UiEvent) {
        push_ui_event(&self.ui_event_queue, &self.ui_wake, plugin, ev);
    }

    pub(crate) fn ui_event_sink(&self, plugin: &PluginId) -> crate::ui_lower::UiEventSink {
        let queue = Rc::clone(&self.ui_event_queue);
        let id = plugin.clone();
        let wake = Arc::clone(&self.ui_wake);
        Rc::new(move |ev| push_ui_event(&queue, &wake, id.clone(), ev))
    }

    pub(crate) fn record_plugin_log(
        &mut self,
        plugin: &PluginId,
        level: &'static str,
        msg: String,
    ) {
        self.plugin_logs.push((plugin.clone(), level, msg));
    }

    fn seed_native_plugin(
        &mut self,
        runtime: &SlotRuntime,
        topics: &BTreeSet<Topic>,
        next: &mut VecDeque<Event>,
    ) -> Result<Vec<HostEffect>, RuntimeError> {
        let mut effects = runtime.take_initial_effects();
        let clock_seed = self.last_clock.as_ref().or_else(|| self.feeds.last_clock());
        for topic in topics {
            let Some(payload) = sample_initial_topic(
                self.platform.as_ref(),
                topic,
                clock_seed,
                self.last_wm.as_ref(),
                self.last_weather.as_ref(),
                self.last_agents.as_ref(),
            ) else {
                continue;
            };
            if let TopicPayload::NowPlaying(ref snap) = payload {
                Self::update_now_playing_artwork(
                    &mut self.last_artwork_url,
                    &self.artwork_cache,
                    snap,
                );
            }
            let already_cached = self.shell.hub().has_live_latest(topic);
            next.push_back(Event::TopicPublished {
                topic: topic.clone(),
                value: payload.clone(),
            });
            if already_cached {
                continue;
            }
            match runtime.dispatch(|s| s.dispatch_topic(payload)) {
                Ok(mut more) => effects.append(&mut more),
                Err(Some(err)) => return Err(err),
                Err(None) => {}
            }
        }
        Ok(effects)
    }

    pub(crate) fn update_now_playing_artwork(
        last_artwork_url: &mut Option<Arc<str>>,
        artwork_cache: &std::cell::RefCell<crate::ui_lower::ArtworkCache>,
        snap: &gary_types::NowPlayingSnapshot,
    ) {
        let unchanged = match (&*last_artwork_url, &snap.artwork) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
            _ => false,
        };
        if unchanged {
            return;
        }
        *last_artwork_url = snap.artwork.clone();
        if let Some(url) = snap.artwork.as_deref()
            && let Ok(mut cache) = artwork_cache.try_borrow_mut()
        {
            let _ = cache.resolve(url);
        }
    }

    pub(crate) fn drain_feed_wakes(&mut self, now: Instant, queue: &mut VecDeque<Event>) -> bool {
        let bits = self.feed_dirty_bits.swap(0, Ordering::AcqRel);
        if bits == 0 {
            return false;
        }
        let mut any = false;
        for cap in CapabilityName::ALL {
            if (bits & cap.bit()) != 0 {
                self.refresh_topic_now(now, cap, queue);
                any = true;
            }
        }
        any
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
        let targets: Vec<PluginId> = self
            .plugins
            .keys()
            .filter(|id| {
                self.shell
                    .catalog()
                    .get(*id)
                    .is_some_and(|m| m.subscribes.contains(&now_playing_topic))
            })
            .cloned()
            .collect();
        let any = !targets.is_empty();
        for plugin in targets {
            self.mark_plugin_dirty(&plugin);
        }
        any
    }

    pub(crate) fn invoke_native_plugin(
        &mut self,
        now: Instant,
        plugin: &PluginId,
        label: &str,
        next: &mut VecDeque<Event>,
        f: impl FnOnce(&mut dyn gary_plugin_sdk::DynPluginSlot) -> Result<Vec<HostEffect>, RuntimeError>,
    ) {
        let (has_bar, mounted_surfaces) = self
            .shell
            .catalog()
            .get(plugin)
            .map(|m| {
                let mut mounted_set = BTreeSet::new();
                for (key, state) in self.shell.surfaces().mounts() {
                    if &key.plugin == plugin
                        && matches!(state, gary_core::MountState::Mounted { .. })
                        && let Some(surf) = gary_plugin_sdk::Surface::parse(key.surface.as_str())
                    {
                        mounted_set.insert(surf);
                    }
                }
                let mounted: Vec<gary_plugin_sdk::Surface> = mounted_set.into_iter().collect();
                (m.has_bar_item, mounted)
            })
            .unwrap_or((false, Vec::new()));
        let Some(runtime) = self.plugins.get(plugin).cloned() else {
            return;
        };
        match runtime.dispatch_diff(has_bar, &mounted_surfaces, f) {
            Ok((effects, bar_changed, surface_changed)) => {
                if bar_changed {
                    self.mark_bar_dirty();
                }
                if surface_changed {
                    self.dirty.dirty_surfaces.insert(plugin.clone());
                }
                if !effects.is_empty() {
                    self.apply_native_effects(now, plugin, effects, next);
                }
            }
            Err(Some(err)) => {
                self.record_plugin_log(plugin, "error", format!("{label}: {err}"));
            }
            Err(None) => {
                eprintln!("gary: plugin {label} ({plugin}): re-entrant borrow skipped");
            }
        }
    }

    fn publish_awake_if_changed(&mut self, next_mode: AwakeMode, next: &mut VecDeque<Event>) {
        if self.last_broadcast_awake == next_mode {
            return;
        }
        self.last_broadcast_awake = next_mode;
        if let Some(tc) = TopicCapability::try_new(CapabilityName::Power) {
            next.push_back(Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::Power(next_mode),
            });
        }
    }

    pub(crate) fn refresh_topic_now(
        &mut self,
        now: Instant,
        cap: CapabilityName,
        next: &mut VecDeque<Event>,
    ) {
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

    fn spawn_native_action(
        &self,
        plugin: PluginId,
        id: RequestId,
        label: &'static str,
        refresh: Option<CapabilityName>,
        task: impl FnOnce(Arc<dyn Platform>) -> Result<(), String> + Send + 'static,
    ) {
        if self.plugins.contains_key(&plugin) {
            let platform = Arc::clone(&self.platform);
            self.native_async
                .run_action(plugin, id, label, refresh, move || task(platform));
        }
    }

    pub(crate) fn apply_native_effects(
        &mut self,
        now: Instant,
        plugin: &PluginId,
        effects: Vec<HostEffect>,
        next: &mut VecDeque<Event>,
    ) {
        let mut reloaded_disk = false;
        for effect in effects {
            if !self.plugins.contains_key(plugin) {
                break;
            }
            let toggle = matches!(&effect, HostEffect::SurfaceToggle(_));
            match effect {
                HostEffect::SurfaceSummon(surface) | HostEffect::SurfaceToggle(surface) => {
                    if let Ok(surf) = SurfaceName::parse(surface.as_str()) {
                        let addr = SurfaceAddress::new(plugin.clone(), surf);
                        self.handle_surface_request(now, plugin, addr, toggle, next);
                    }
                }
                HostEffect::SurfaceHide(surface) => {
                    if let Ok(surf) = SurfaceName::parse(surface.as_str()) {
                        let addr = SurfaceAddress::new(plugin.clone(), surf);
                        next.push_back(Event::HideSurface { address: addr });
                    }
                }
                HostEffect::TimerSet { key: token, delay } => {
                    if token == 0 {
                        continue;
                    }
                    let deadline = now.saturating_add(Duration::from_millis(delay.value()));
                    self.plugin_timers.insert((plugin.clone(), token), deadline);
                }
                HostEffect::TimerCancel(token) => {
                    self.plugin_timers.remove(&(plugin.clone(), token));
                }
                HostEffect::AgentsRefresh { force } => {
                    if let Some(bridge) = self.agents_bridge.as_ref() {
                        bridge.request_refresh(force);
                    }
                }
                HostEffect::AgentsSetEnabled { provider, enabled } => {
                    if let Some(bridge) = self.agents_bridge.as_ref() {
                        bridge.set_enabled(provider, enabled);
                    }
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
                    self.native_async.run_load_airplay(
                        plugin.clone(),
                        id,
                        Arc::clone(&self.platform),
                    );
                }
                HostEffect::AudioSelectAirplay { id, name } => {
                    self.spawn_native_action(
                        plugin.clone(),
                        id,
                        "select_airplay",
                        Some(CapabilityName::Audio),
                        move |platform| platform.select_airplay(&name),
                    );
                }
                HostEffect::BrightnessSet { level, display } => {
                    let disp_id = match display.as_deref() {
                        Some(raw) => match DisplayId::parse(raw) {
                            Ok(id) => Some(id),
                            Err(err) => {
                                self.record_plugin_log(
                                    plugin,
                                    "warn",
                                    format!("invalid brightness display {raw:?}: {err}"),
                                );
                                continue;
                            }
                        },
                        None => None,
                    };
                    let _ok = self
                        .platform
                        .set_brightness(disp_id.as_ref(), level.value());
                    self.refresh_topic_now(now, CapabilityName::Brightness, next);
                }
                HostEffect::CalendarRequestAccess => {
                    let platform = Arc::clone(&self.platform);
                    let bits = Arc::clone(&self.feed_dirty_bits);
                    let wake = Arc::clone(&self.ui_wake);
                    self.native_async.run_detached("calendar-access", move || {
                        let _ = platform
                            .permissions()
                            .request(gary_types::Permission::Calendars);
                        bits.fetch_or(CapabilityName::Calendar.bit(), Ordering::AcqRel);
                        fire_wake(&wake);
                    });
                }
                HostEffect::CalendarOpenUrl(url) => {
                    let platform = Arc::clone(&self.platform);
                    self.native_async.run_detached("calendar-open", move || {
                        if let Err(err) = platform.open_url(&url) {
                            eprintln!("gary: calendar open ({url}): {err}");
                        }
                    });
                }
                HostEffect::BluetoothSetPower(enabled) => {
                    let _ok = self.platform.set_bluetooth_power(enabled);
                    self.refresh_topic_now(now, CapabilityName::Bluetooth, next);
                }
                HostEffect::BluetoothDiscover(enabled) => {
                    if let Err(err) = self.platform.bluetooth_discover(plugin.as_str(), enabled) {
                        self.record_plugin_log(
                            plugin,
                            "warn",
                            format!("bluetooth discover: {err}"),
                        );
                    }
                    self.refresh_topic_now(now, CapabilityName::Bluetooth, next);
                }
                HostEffect::BluetoothConnect { id, address } => {
                    self.spawn_native_action(
                        plugin.clone(),
                        id,
                        "bluetooth_connect",
                        Some(CapabilityName::Bluetooth),
                        move |platform| platform.bluetooth_connect(&address).map(|_| ()),
                    );
                }
                HostEffect::BluetoothDisconnect { id, address } => {
                    self.spawn_native_action(
                        plugin.clone(),
                        id,
                        "bluetooth_disconnect",
                        Some(CapabilityName::Bluetooth),
                        move |platform| platform.bluetooth_disconnect(&address).map(|_| ()),
                    );
                }
                HostEffect::BluetoothPair { id, address } => {
                    self.spawn_native_action(
                        plugin.clone(),
                        id,
                        "bluetooth_pair",
                        Some(CapabilityName::Bluetooth),
                        move |platform| platform.bluetooth_pair(&address).map(|_| ()),
                    );
                }
                HostEffect::BluetoothRequestAccess => {
                    if let Err(err) = self.platform.bluetooth_request_access() {
                        self.record_plugin_log(plugin, "warn", format!("bluetooth access: {err}"));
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
                        self.record_plugin_log(plugin, "warn", format!("wifi power: {err}"));
                    }
                    self.refresh_topic_now(now, CapabilityName::WiFi, next);
                }
                HostEffect::WifiScan(id) => {
                    self.native_async
                        .run_wifi_scan(plugin.clone(), id, Arc::clone(&self.platform));
                }
                HostEffect::WifiJoin { id, ssid, password } => {
                    self.spawn_native_action(
                        plugin.clone(),
                        id,
                        "wifi_join",
                        Some(CapabilityName::WiFi),
                        move |platform| {
                            platform
                                .wifi_join(&ssid, password.as_ref().map(|p| p.as_str()))
                                .map(|_| ())
                        },
                    );
                }
                HostEffect::WifiForget { id, ssid } => {
                    self.spawn_native_action(
                        plugin.clone(),
                        id,
                        "wifi_forget",
                        Some(CapabilityName::WiFi),
                        move |platform| platform.wifi_forget(&ssid).map(|_| ()),
                    );
                }
                HostEffect::WifiRequestLocation => {
                    if let Err(err) = self.platform.wifi_request_location() {
                        self.record_plugin_log(plugin, "warn", format!("wifi location: {err}"));
                    }
                    self.refresh_topic_now(now, CapabilityName::WiFi, next);
                }
                HostEffect::PowerSetAwake(mode) => {
                    if let Err(err) = self.platform.set_stay_awake(mode) {
                        self.record_plugin_log(plugin, "warn", format!("stay awake: {err}"));
                    }
                    let next_mode = self.platform.stay_awake_mode();
                    self.awake_owner = (next_mode != AwakeMode::Off).then(|| plugin.clone());
                    self.publish_awake_if_changed(next_mode, next);
                }
                HostEffect::PowerExecute(action) => {
                    if let Err(err) = self.platform.power_action(action) {
                        self.record_plugin_log(plugin, "error", format!("power {action:?}: {err}"));
                    }
                }
                HostEffect::LogWarn(msg) => self.record_plugin_log(plugin, "warn", msg),
                HostEffect::ReloadConfig => {
                    if reloaded_disk {
                        continue;
                    }
                    match self.enqueue_disk_reload(next) {
                        Ok(()) => reloaded_disk = true,
                        Err(err) => {
                            self.record_plugin_log(
                                plugin,
                                "error",
                                format!("reload config: {err}"),
                            );
                        }
                    }
                }
                HostEffect::WmSwitchWorkspace(workspace) => {
                    let sock = self.paths.wm_socket();
                    self.native_async.run_detached("wm-switch", move || {
                        if let Err(err) = crate::wm_bridge::switch_workspace(&sock, &workspace) {
                            eprintln!("gary: wm switch ({workspace}): {err}");
                        }
                    });
                }
            }
        }
    }

    pub(crate) fn drain_wm_updates(&mut self, queue: &mut VecDeque<Event>) -> bool {
        let Some(snap) = self
            .wm_bridge
            .as_ref()
            .and_then(crate::wm_bridge::WmBridge::drain)
        else {
            return false;
        };
        let Some(tc) = TopicCapability::try_new(CapabilityName::Wm) else {
            return false;
        };
        let arc = Arc::new(snap);
        self.last_wm = Some(Arc::clone(&arc));
        queue.push_back(Event::TopicPublished {
            topic: Topic::Capability(tc),
            value: TopicPayload::Wm(arc),
        });
        true
    }

    pub(crate) fn drain_weather_updates(&mut self, queue: &mut VecDeque<Event>) -> bool {
        let Some(snap) = self
            .weather_bridge
            .as_ref()
            .and_then(crate::weather_bridge::WeatherBridge::drain)
        else {
            return false;
        };
        let Some(tc) = TopicCapability::try_new(CapabilityName::Weather) else {
            return false;
        };
        let arc = Arc::new(snap);
        self.last_weather = Some(Arc::clone(&arc));
        queue.push_back(Event::TopicPublished {
            topic: Topic::Capability(tc),
            value: TopicPayload::Weather(arc),
        });
        true
    }

    pub(crate) fn drain_agents_updates(&mut self, queue: &mut VecDeque<Event>) -> bool {
        let Some(snap) = self
            .agents_bridge
            .as_ref()
            .and_then(crate::agents_bridge::AgentsBridge::drain)
        else {
            return false;
        };
        let Some(tc) = TopicCapability::try_new(CapabilityName::Agents) else {
            return false;
        };
        let arc = Arc::new(snap);
        self.last_agents = Some(Arc::clone(&arc));
        queue.push_back(Event::TopicPublished {
            topic: Topic::Capability(tc),
            value: TopicPayload::Agents(arc),
        });
        true
    }

    pub(crate) fn sync_weather_bridge(&mut self) {
        if !self.drives_system {
            return;
        }
        let Some(weather_topic) =
            TopicCapability::try_new(CapabilityName::Weather).map(Topic::Capability)
        else {
            return;
        };
        if !self.shell.hub().running_feeds().contains(&weather_topic) {
            return;
        }
        let desired = Some(crate::weather_bridge::WeatherSettings::builtin());
        let current = self
            .weather_bridge
            .as_ref()
            .map(crate::weather_bridge::WeatherBridge::settings);
        if desired.as_ref() == current {
            return;
        }
        self.weather_bridge = None;
        if let Some(settings) = desired {
            self.weather_bridge = Some(crate::weather_bridge::WeatherBridge::start(
                settings,
                Arc::clone(&self.ui_wake),
            ));
        } else {
            self.last_weather = None;
        }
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
            if !self.plugins.contains_key(&item.plugin) {
                continue;
            }
            let id = item.id;
            let result = item.result;
            let refresh = item.refresh;
            let label = format!("async {id}");
            self.invoke_native_plugin(now, &item.plugin, &label, queue, |s| {
                s.dispatch_async(id, result)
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
        for (plugin, ev) in events {
            self.invoke_native_plugin(now, &plugin, "ui event", queue, |s| s.dispatch_ui_event(ev));
        }
        true
    }

    pub(crate) fn fire_due_plugin_timers(
        &mut self,
        now: Instant,
        queue: &mut VecDeque<Event>,
    ) -> usize {
        let due: Vec<(PluginId, u64)> = self
            .plugin_timers
            .iter()
            .filter(|(_, deadline)| **deadline <= now)
            .map(|(k, _)| k.clone())
            .collect();
        let mut fired = 0usize;
        for (plugin, token) in due {
            let Some(deadline) = self.plugin_timers.remove(&(plugin.clone(), token)) else {
                continue;
            };
            if deadline > now {
                self.plugin_timers.insert((plugin, token), deadline);
                continue;
            }
            let label = format!("timer #{token}");
            self.invoke_native_plugin(now, &plugin, &label, queue, |s| s.dispatch_timer(token));
            fired += 1;
        }
        fired
    }

    pub(crate) fn notify_surface_event(
        &mut self,
        now: Instant,
        plugin: &PluginId,
        ev: SurfaceEvent,
        label: &str,
        next: &mut VecDeque<Event>,
    ) {
        if matches!(ev, SurfaceEvent::Closed(_)) {
            if let Some(rt) = self.plugins.get(plugin) {
                rt.clear_hovered_marquees();
            }
            self.headless.clear_interactive();
        }
        self.invoke_native_plugin(now, plugin, label, next, |s| s.dispatch_surface(ev));
    }

    pub(crate) fn drain_plugin_logs_for_disk(&mut self) -> Vec<(PluginId, &'static str, String)> {
        std::mem::take(&mut self.plugin_logs)
    }
}
