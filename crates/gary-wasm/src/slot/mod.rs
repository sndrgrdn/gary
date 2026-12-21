//! Wasmtime Component Model engine, lifecycle state machine, and per-slot plugin instance.

mod host;

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;

use gary_types::{
    AirPlayTarget, AwakeMode, CapabilityName, ClockSnapshot, InvariantViolation, MediaKey,
    Modifiers, Platform, PowerAction, Topic, TopicCapability, TopicPayload, WifiNetwork, ensure,
};
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Cache, CacheConfig, Config, Engine, Store};

use self::host::{LogLevel, SlotState};
use crate::convert::{
    airplay_to_wit, audio_snapshot_to_wit, awake_mode_to_wit, battery_snapshot_to_wit,
    bluetooth_snapshot_to_wit, brightness_snapshot_to_wit, clock_snapshot_to_wit,
    focus_snapshot_to_wit, media_key_event_from_gary, now_playing_snapshot_to_wit,
    topic_update_from_payload, wifi_network_to_wit, wifi_snapshot_to_wit,
};
use crate::error::WasmError;
use crate::tree::ValidatedTree;

wasmtime::component::bindgen!({
    path: "../../wit",
    world: "plugin",
});

use gary::plugin::{events, ui};

pub(super) const MAX_COMMANDS_PER_CALL: usize = 256;
pub(super) const MAX_LOGS: usize = 256;
pub(super) const MAX_LOG_BYTES: usize = 4096;

const INSTANTIATE_FUEL: u64 = 200_000_000;
const CALL_FUEL: u64 = 50_000_000;

/// Host command emitted by a Wasm plugin and queued for the shell driver to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostCommand {
    SurfaceSummon(String),
    SurfaceHide(String),
    SurfaceToggle(String),
    TimerAfter {
        token: u64,
        delay_ms: u64,
    },
    TimerCancel(u64),
    PowerAwakeChanged(AwakeMode),
    RefreshTopic(CapabilityName),
    LoadAirplay,
    SelectAirplay(String),
    BluetoothConnect(String),
    BluetoothDisconnect(String),
    BluetoothPair(String),
    WifiScan,
    WifiJoin {
        ssid: String,
        password: Option<String>,
    },
    WifiForget(String),
    PowerExecute(PowerAction),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SlotLifecycle {
    Active,
    Trapped(String),
}

fn prepare_cache_dir(dir: &Path) -> Result<std::path::PathBuf, WasmError> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(WasmError::Io(format!(
                    "refusing symlink wasm cache dir {}",
                    dir.display()
                )));
            }
            if !meta.file_type().is_dir() {
                return Err(WasmError::Io(format!(
                    "wasm cache path is not a directory: {}",
                    dir.display()
                )));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            std::fs::create_dir_all(dir)
                .map_err(|e| WasmError::Io(format!("create wasm cache {}: {e}", dir.display())))?;
        }
        Err(err) => {
            return Err(WasmError::Io(format!(
                "inspect wasm cache {}: {err}",
                dir.display()
            )));
        }
    }

    let meta = std::fs::symlink_metadata(dir)
        .map_err(|e| WasmError::Io(format!("inspect wasm cache {}: {e}", dir.display())))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(WasmError::Io(format!(
            "wasm cache path must be a non-symlink directory: {}",
            dir.display()
        )));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| WasmError::Io(format!("chmod 0700 wasm cache {}: {e}", dir.display())))?;
    }

    std::fs::canonicalize(dir)
        .map_err(|e| WasmError::Io(format!("resolve wasm cache {}: {e}", dir.display())))
}

/// Reusable Wasmtime Component Model engine and pre-bound linker.
pub struct WasmEngine {
    engine: Engine,
    linker: Linker<SlotState>,
}

impl WasmEngine {
    /// Creates a new Component Model engine with WASI P2 and Gary host interfaces linked
    /// and compilation caching disabled.
    pub fn new() -> Result<Self, WasmError> {
        Self::with_cache_dir(None)
    }

    /// Creates a new Component Model engine with WASI P2 and Gary host interfaces linked,
    /// optionally enabling Wasmtime's safe on-disk compilation cache in `cache_dir`.
    pub fn with_cache_dir(cache_dir: Option<&Path>) -> Result<Self, WasmError> {
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.consume_fuel(true);
        if let Some(dir) = cache_dir {
            let abs_dir = prepare_cache_dir(dir)?;
            let mut cache_config = CacheConfig::new();
            cache_config.with_directory(&abs_dir);
            let cache = Cache::new(cache_config).map_err(|e| {
                WasmError::Io(format!("configure wasm cache {}: {e}", abs_dir.display()))
            })?;
            config.cache(Some(cache));
        }
        let engine = Engine::new(&config).map_err(|e| WasmError::Compile(e.to_string()))?;
        let mut linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)
            .map_err(|e| WasmError::Instantiate(e.to_string()))?;
        Plugin::add_to_linker::<_, HasSelf<SlotState>>(&mut linker, |state| state)
            .map_err(|e| WasmError::Instantiate(e.to_string()))?;
        Ok(Self { engine, linker })
    }
}

/// Live instantiated Wasm plugin component bound to a capability-gated `Platform`.
pub struct WasmPluginSlot {
    store: Store<SlotState>,
    plugin: Plugin,
    lifecycle: SlotLifecycle,
    tree_cache: BTreeMap<String, Option<ValidatedTree>>,
}

impl WasmPluginSlot {
    /// Loads and instantiates a `.wasm` component file safely with zero `unsafe`.
    pub fn load_file(
        engine: &WasmEngine,
        path: &Path,
        holder: impl Into<String>,
        platform: Arc<dyn Platform>,
        allowed_uses: BTreeSet<CapabilityName>,
        subscribed_topics: BTreeSet<Topic>,
    ) -> Result<Self, WasmError> {
        let bytes = std::fs::read(path)
            .map_err(|e| WasmError::Io(format!("read {}: {e}", path.display())))?;
        Self::load_bytes(
            engine,
            &bytes,
            holder,
            platform,
            allowed_uses,
            subscribed_topics,
        )
    }

    /// Compiles and instantiates raw `.wasm` component bytes safely with zero `unsafe`.
    pub fn load_bytes(
        engine: &WasmEngine,
        bytes: &[u8],
        holder: impl Into<String>,
        platform: Arc<dyn Platform>,
        allowed_uses: BTreeSet<CapabilityName>,
        subscribed_topics: BTreeSet<Topic>,
    ) -> Result<Self, WasmError> {
        let holder = holder.into();
        if holder.trim().is_empty() {
            return Err(WasmError::Instantiate(
                "plugin holder must not be empty".to_owned(),
            ));
        }
        let component = Component::from_binary(&engine.engine, bytes)
            .map_err(|e| WasmError::Compile(e.to_string()))?;
        let mut store = Store::new(
            &engine.engine,
            SlotState::new(holder, platform, allowed_uses, subscribed_topics),
        );
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(INSTANTIATE_FUEL)
            .map_err(|e| WasmError::Instantiate(e.to_string()))?;
        let plugin = Plugin::instantiate(&mut store, &component, &engine.linker)
            .map_err(|e| WasmError::Instantiate(e.to_string()))?;
        Ok(Self {
            store,
            plugin,
            lifecycle: SlotLifecycle::Active,
            tree_cache: BTreeMap::new(),
        })
    }

    /// Returns `true` if a previous guest call trapped and poisoned this slot instance.
    #[must_use]
    pub fn is_trapped(&self) -> bool {
        matches!(self.lifecycle, SlotLifecycle::Trapped(_))
    }

    /// Updates the host-cached `now-playing` artwork data URL rendered by `now-playing-artwork`.
    pub fn set_now_playing_artwork(&mut self, artwork: Option<String>) {
        self.store.data_mut().now_playing_artwork = artwork;
    }

    /// Returns the host-cached `now-playing` artwork data URL, if any.
    #[must_use]
    pub fn now_playing_artwork(&self) -> Option<&str> {
        self.store.data().now_playing_artwork.as_deref()
    }

    fn is_subscribed(&self, cap: CapabilityName) -> bool {
        TopicCapability::new(cap).is_ok_and(|tc| {
            self.store
                .data()
                .subscribed_topics
                .contains(&Topic::Capability(tc))
        })
    }

    fn call_guest<T>(
        &mut self,
        f: impl FnOnce(&mut Store<SlotState>, &Plugin) -> wasmtime::Result<T>,
    ) -> Result<T, WasmError> {
        if let SlotLifecycle::Trapped(ref reason) = self.lifecycle {
            return Err(WasmError::Trapped(reason.clone()));
        }
        let cmd_len = self.store.data().commands.len();
        self.store
            .set_fuel(CALL_FUEL)
            .map_err(|e| WasmError::Call(e.to_string()))?;
        match f(&mut self.store, &self.plugin) {
            Ok(value) => Ok(value),
            Err(err) => {
                self.store.data_mut().commands.truncate(cmd_len);
                let msg = err.to_string();
                self.lifecycle = SlotLifecycle::Trapped(msg.clone());
                Err(WasmError::Trapped(msg))
            }
        }
    }

    fn call_on_topic(&mut self, update: &events::TopicUpdate) -> Result<(), WasmError> {
        self.tree_cache.clear();
        self.call_guest(|store, plugin| plugin.gary_plugin_lifecycle().call_on_topic(store, update))
    }

    fn call_on_media_key(&mut self, ev: events::MediaKeyEvent) -> Result<(), WasmError> {
        self.tree_cache.clear();
        self.call_guest(|store, plugin| plugin.gary_plugin_lifecycle().call_on_media_key(store, ev))
    }

    fn call_on_surface(&mut self, ev: &events::SurfaceEvent) -> Result<(), WasmError> {
        self.tree_cache.clear();
        self.call_guest(|store, plugin| plugin.gary_plugin_lifecycle().call_on_surface(store, ev))
    }

    /// Seeds subscribed platform topic snapshots and stay-awake mode (when relevant to the slot's
    /// subscriptions or capabilities) directly from `Platform`.
    pub fn seed_platform_topics(&mut self, clock: Option<&ClockSnapshot>) -> Result<(), WasmError> {
        if let Some(c) = clock
            && self.is_subscribed(CapabilityName::Clock)
        {
            self.call_on_topic(&events::TopicUpdate::Clock(clock_snapshot_to_wit(c)))?;
        }
        if self.is_subscribed(CapabilityName::Audio) {
            let snap = self.store.data().platform.audio_snapshot();
            self.call_on_topic(&events::TopicUpdate::Audio(audio_snapshot_to_wit(&snap)))?;
        }
        if self.is_subscribed(CapabilityName::Brightness) {
            let snap = self.store.data().platform.brightness_snapshot();
            self.call_on_topic(&events::TopicUpdate::Brightness(
                brightness_snapshot_to_wit(&snap),
            ))?;
        }
        if self.is_subscribed(CapabilityName::Bluetooth) {
            let snap = self.store.data().platform.bluetooth_snapshot();
            self.call_on_topic(&events::TopicUpdate::Bluetooth(bluetooth_snapshot_to_wit(
                &snap,
            )))?;
        }
        if self.is_subscribed(CapabilityName::NowPlaying) {
            let raw_np = self.store.data().platform.now_playing_snapshot();
            self.store.data_mut().now_playing_artwork = raw_np.artwork.clone();
            self.call_on_topic(&events::TopicUpdate::NowPlaying(
                now_playing_snapshot_to_wit(&raw_np),
            ))?;
        }
        if self.is_subscribed(CapabilityName::WiFi) {
            let snap = self.store.data().platform.wifi_snapshot();
            self.call_on_topic(&events::TopicUpdate::Wifi(wifi_snapshot_to_wit(&snap)))?;
        }
        if self.is_subscribed(CapabilityName::Battery) {
            let snap = self.store.data().platform.battery_snapshot();
            self.call_on_topic(&events::TopicUpdate::Battery(battery_snapshot_to_wit(
                &snap,
            )))?;
        }
        if self.is_subscribed(CapabilityName::Focus) {
            let snap = self.store.data().platform.focus_snapshot();
            self.call_on_topic(&events::TopicUpdate::Focus(focus_snapshot_to_wit(&snap)))?;
        }
        let wants_power_awake = self
            .store
            .data()
            .allowed_uses
            .contains(&CapabilityName::Power)
            || self.is_subscribed(CapabilityName::Focus)
            || self.is_subscribed(CapabilityName::Battery);
        if wants_power_awake {
            let mode = self.store.data().platform.stay_awake_mode();
            self.call_on_topic(&events::TopicUpdate::PowerAwake(awake_mode_to_wit(mode)))?;
        }
        Ok(())
    }

    /// Delivers a `gary_types::TopicPayload` if its topic is supported by `wit/gary.wit`.
    /// Returns `Ok(true)` when delivered or `Ok(false)` when the payload has no WIT mapping.
    pub fn deliver_topic(&mut self, payload: &TopicPayload) -> Result<bool, WasmError> {
        let Some(update) = topic_update_from_payload(payload) else {
            return Ok(false);
        };
        if let TopicPayload::NowPlaying(np) = payload {
            self.store.data_mut().now_playing_artwork = np.artwork.clone();
        }
        self.call_on_topic(&update)?;
        Ok(true)
    }

    /// Delivers an asynchronous Wi-Fi scan completion to the plugin.
    pub fn deliver_wifi_scan(
        &mut self,
        result: Result<&[WifiNetwork], &str>,
    ) -> Result<(), WasmError> {
        let wit_res = match result {
            Ok(list) => Ok(list.iter().map(wifi_network_to_wit).collect()),
            Err(msg) => Err(msg.to_owned()),
        };
        self.call_on_topic(&events::TopicUpdate::WifiScan(wit_res))
    }

    /// Delivers an asynchronous AirPlay targets listing completion to the plugin.
    pub fn deliver_airplay_targets(
        &mut self,
        result: Result<&[AirPlayTarget], &str>,
    ) -> Result<(), WasmError> {
        let wit_res = match result {
            Ok(list) => Ok(list.iter().map(airplay_to_wit).collect()),
            Err(msg) => Err(msg.to_owned()),
        };
        self.call_on_topic(&events::TopicUpdate::AirplayTargets(wit_res))
    }

    /// Delivers a stay-awake mode update to the plugin.
    pub fn deliver_awake_mode(&mut self, mode: AwakeMode) -> Result<(), WasmError> {
        self.call_on_topic(&events::TopicUpdate::PowerAwake(awake_mode_to_wit(mode)))
    }

    /// Renders `surface` (returning the cached validated tree when no input events occurred).
    pub fn render(&mut self, surface: &str) -> Result<Option<ValidatedTree>, WasmError> {
        if let SlotLifecycle::Trapped(ref reason) = self.lifecycle {
            return Err(WasmError::Trapped(reason.clone()));
        }
        if let Some(cached) = self.tree_cache.get(surface) {
            return Ok(cached.clone());
        }
        let cmd_len = self.store.data().commands.len();
        let maybe_tree = self.call_guest(|store, plugin| {
            plugin.gary_plugin_lifecycle().call_render(store, surface)
        })?;
        let validated = match maybe_tree.map(ValidatedTree::parse).transpose() {
            Ok(v) => v,
            Err(err) => {
                self.store.data_mut().commands.truncate(cmd_len);
                return Err(err);
            }
        };
        self.tree_cache
            .insert(surface.to_owned(), validated.clone());
        Ok(validated)
    }

    /// Dispatches a Rune UI event back to the plugin.
    pub fn on_ui_event(&mut self, ev: ui::UiEvent) -> Result<(), WasmError> {
        self.tree_cache.clear();
        self.call_guest(|store, plugin| plugin.gary_plugin_lifecycle().call_on_ui_event(store, ev))
    }

    /// Dispatches a hardware media key event when mapped by `wit/gary.wit`.
    /// Returns `Ok(true)` when delivered or `Ok(false)` when unmapped.
    pub fn on_media_key(
        &mut self,
        key: MediaKey,
        down: bool,
        modifiers: Modifiers,
    ) -> Result<bool, WasmError> {
        let Some(ev) = media_key_event_from_gary(key, down, modifiers) else {
            return Ok(false);
        };
        self.call_on_media_key(ev)?;
        Ok(true)
    }

    /// Notifies the plugin that `surface` was opened.
    pub fn on_surface_opened(&mut self, surface: &str) -> Result<(), WasmError> {
        self.call_on_surface(&events::SurfaceEvent::Opened(surface.to_owned()))
    }

    /// Notifies the plugin that `surface` was closed.
    pub fn on_surface_closed(&mut self, surface: &str) -> Result<(), WasmError> {
        self.call_on_surface(&events::SurfaceEvent::Closed(surface.to_owned()))
    }

    /// Notifies the plugin that one-shot timer `token` fired.
    pub fn on_timer(&mut self, token: u64) -> Result<(), WasmError> {
        self.tree_cache.clear();
        self.call_guest(|store, plugin| plugin.gary_plugin_lifecycle().call_on_timer(store, token))
    }

    /// Raw WIT topic delivery entry point for hostile fuzzing and Tear models.
    #[cfg(feature = "test-support")]
    pub fn on_topic_wit(&mut self, update: &events::TopicUpdate) -> Result<(), WasmError> {
        self.call_on_topic(update)
    }

    /// Raw WIT media-key entry point for hostile fuzzing and Tear models.
    #[cfg(feature = "test-support")]
    pub fn on_media_key_wit(&mut self, ev: events::MediaKeyEvent) -> Result<(), WasmError> {
        self.call_on_media_key(ev)
    }

    /// Raw WIT surface-event entry point for hostile fuzzing and Tear models.
    #[cfg(feature = "test-support")]
    pub fn on_surface_wit(&mut self, ev: &events::SurfaceEvent) -> Result<(), WasmError> {
        self.call_on_surface(ev)
    }

    /// Drains all queued host commands emitted since the previous drain.
    pub fn drain_commands(&mut self) -> Vec<HostCommand> {
        std::mem::take(&mut self.store.data_mut().commands)
    }

    /// Drains all buffered log lines formatted with their severity prefix.
    pub fn drain_logs(&mut self) -> Vec<String> {
        self.store
            .data_mut()
            .logs
            .drain(..)
            .map(|entry| format!("{}: {}", entry.level.as_str(), entry.message))
            .collect()
    }

    /// Returns borrowed error-level log messages currently buffered.
    #[must_use]
    pub fn error_logs(&self) -> Vec<&str> {
        self.store
            .data()
            .logs
            .iter()
            .filter(|entry| entry.level == LogLevel::Error)
            .map(|entry| entry.message.as_str())
            .collect()
    }

    /// Verifies host-side slot state, tree cache, timer token, and capability invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let data = self.store.data();
        ensure(!data.holder.trim().is_empty(), "WasmPluginSlot", || {
            "holder must not be empty".to_owned()
        })?;
        ensure(data.next_timer_token >= 1, "WasmPluginSlot", || {
            format!("next_timer_token {} < 1", data.next_timer_token)
        })?;
        ensure(
            data.commands.len() <= MAX_COMMANDS_PER_CALL,
            "WasmPluginSlot",
            || format!("commands {} > {MAX_COMMANDS_PER_CALL}", data.commands.len()),
        )?;
        ensure(data.logs.len() <= MAX_LOGS, "WasmPluginSlot", || {
            format!("logs {} > {MAX_LOGS}", data.logs.len())
        })?;
        for entry in &data.logs {
            ensure(
                entry.message.len() <= MAX_LOG_BYTES,
                "WasmPluginSlot",
                || format!("log message len {} > {MAX_LOG_BYTES}", entry.message.len()),
            )?;
        }
        for tree in self.tree_cache.values().flatten() {
            tree.check_invariants()?;
        }
        let mut seen_timers = BTreeSet::new();
        for cmd in &data.commands {
            match cmd {
                HostCommand::TimerAfter { token, .. } => {
                    ensure(
                        *token >= 1 && *token < data.next_timer_token,
                        "WasmPluginSlot",
                        || format!("timer token {token} outside 1..{}", data.next_timer_token),
                    )?;
                    ensure(seen_timers.insert(*token), "WasmPluginSlot", || {
                        format!("duplicate queued TimerAfter token {token}")
                    })?;
                }
                HostCommand::PowerAwakeChanged(_) | HostCommand::PowerExecute(_) => {
                    ensure(
                        data.allowed_uses.contains(&CapabilityName::Power),
                        "WasmPluginSlot",
                        || "unauthorized Power command queued".to_owned(),
                    )?;
                }
                HostCommand::LoadAirplay | HostCommand::SelectAirplay(_) => {
                    ensure(
                        data.allowed_uses.contains(&CapabilityName::Audio),
                        "WasmPluginSlot",
                        || "unauthorized Audio command queued".to_owned(),
                    )?;
                }
                HostCommand::BluetoothConnect(_)
                | HostCommand::BluetoothDisconnect(_)
                | HostCommand::BluetoothPair(_) => {
                    ensure(
                        data.allowed_uses.contains(&CapabilityName::Bluetooth),
                        "WasmPluginSlot",
                        || "unauthorized Bluetooth command queued".to_owned(),
                    )?;
                }
                HostCommand::WifiScan
                | HostCommand::WifiJoin { .. }
                | HostCommand::WifiForget(_) => {
                    ensure(
                        data.allowed_uses.contains(&CapabilityName::WiFi),
                        "WasmPluginSlot",
                        || "unauthorized WiFi command queued".to_owned(),
                    )?;
                }
                HostCommand::SurfaceSummon(_)
                | HostCommand::SurfaceHide(_)
                | HostCommand::SurfaceToggle(_)
                | HostCommand::TimerCancel(_)
                | HostCommand::RefreshTopic(_) => {}
            }
        }
        Ok(())
    }
}
