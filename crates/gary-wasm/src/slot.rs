//! Wasmtime Component Model engine, capability-gated host traits, and per-slot plugin instance.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Deref;
use std::path::Path;
use std::sync::Arc;

use gary_types::{AwakeMode, CapabilityName, InvariantViolation, Platform, ensure};
use wasmtime::component::{Component, HasSelf, Linker, ResourceTable};
use wasmtime::{Cache, CacheConfig, Config, Engine, Store};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

use crate::convert::{
    airplay_to_wit, audio_scope_from_wit, audio_snapshot_to_wit, awake_mode_from_wit,
    awake_mode_to_wit, battery_snapshot_to_wit, bluetooth_snapshot_to_wit,
    brightness_snapshot_to_wit, focus_snapshot_to_wit, now_playing_command_from_wit,
    now_playing_snapshot_to_wit, power_action_from_wit, wifi_network_to_wit, wifi_snapshot_to_wit,
};
use crate::error::WasmError;

wasmtime::component::bindgen!({
    path: "../../wit",
    world: "plugin",
});

use gary::plugin::{
    audio, battery, bluetooth, brightness, clock, events, focus, log, now_playing, power, screen,
    timer, ui, wifi,
};

/// Host command emitted by a Wasm plugin and queued for the shell driver to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostCommand {
    ScreenSummon(String),
    ScreenHide(String),
    ScreenToggle(String),
    TimerAfter { token: u64, delay_ms: u64 },
    TimerCancel(u64),
    PowerAwakeChanged(AwakeMode),
}

pub(crate) const MAX_TREE_DEPTH: usize = 64;

/// A [`ui::Tree`] verified to be non-empty, in-bounds, acyclic, and within [`MAX_TREE_DEPTH`].
#[derive(Debug, Clone)]
pub struct ValidatedTree(ui::Tree);

impl ValidatedTree {
    /// Parses and validates a raw WIT [`ui::Tree`].
    pub fn parse(tree: ui::Tree) -> Result<Self, WasmError> {
        validate_tree(&tree)?;
        Ok(Self(tree))
    }
}

impl Deref for ValidatedTree {
    type Target = ui::Tree;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LogLevel {
    Info,
    Warn,
    Error,
}

impl LogLevel {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

struct LogEntry {
    level: LogLevel,
    message: String,
}

struct SlotState {
    wasi: WasiCtx,
    table: ResourceTable,
    platform: Arc<dyn Platform>,
    allowed_uses: BTreeSet<CapabilityName>,
    awake_mode: AwakeMode,
    holder: String,
    commands: Vec<HostCommand>,
    next_timer_token: u64,
    logs: Vec<LogEntry>,
}

impl SlotState {
    fn new(
        holder: String,
        platform: Arc<dyn Platform>,
        allowed_uses: BTreeSet<CapabilityName>,
    ) -> Self {
        Self {
            wasi: WasiCtxBuilder::new().build(),
            table: ResourceTable::new(),
            platform,
            allowed_uses,
            awake_mode: AwakeMode::Off,
            holder,
            commands: Vec::new(),
            next_timer_token: 1,
            logs: Vec::new(),
        }
    }

    fn require_cap(&self, cap: CapabilityName) -> Result<(), String> {
        if self.allowed_uses.contains(&cap) {
            Ok(())
        } else {
            Err(format!(
                "capability \"{}\" is not declared in manifest.uses",
                cap.as_str()
            ))
        }
    }
}

impl WasiView for SlotState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl ui::Host for SlotState {}
impl events::Host for SlotState {}

impl clock::Host for SlotState {
    fn format(&mut self, unix: i64, pattern: String) -> String {
        format_utc_clock(unix, &pattern)
    }
}

fn format_utc_clock(unix: i64, pattern: &str) -> String {
    let secs = unix.rem_euclid(86_400);
    let hour = secs / 3_600;
    let minute = (secs % 3_600) / 60;
    let second = secs % 60;
    pattern
        .replace("%H", &format!("{hour:02}"))
        .replace("%M", &format!("{minute:02}"))
        .replace("%S", &format!("{second:02}"))
}

impl audio::Host for SlotState {
    fn latest(&mut self) -> audio::Snapshot {
        if self.allowed_uses.contains(&CapabilityName::Audio) {
            audio_snapshot_to_wit(self.platform.audio_snapshot())
        } else {
            audio::Snapshot {
                devices: Vec::new(),
                output: None,
                input: None,
            }
        }
    }

    fn set_volume(&mut self, volume: f32, scope: audio::Scope) -> Result<(), String> {
        self.require_cap(CapabilityName::Audio)?;
        let clamped = crate::clamp_unit(volume);
        if self
            .platform
            .set_audio_volume(audio_scope_from_wit(scope), clamped)
        {
            Ok(())
        } else {
            Err("audio.set-volume failed".to_owned())
        }
    }

    fn set_muted(&mut self, muted: bool, scope: audio::Scope) -> Result<(), String> {
        self.require_cap(CapabilityName::Audio)?;
        if self
            .platform
            .set_audio_muted(audio_scope_from_wit(scope), muted)
        {
            Ok(())
        } else {
            Err("audio.set-muted failed".to_owned())
        }
    }

    fn set_default_device(&mut self, id: String, scope: audio::Scope) -> Result<(), String> {
        self.require_cap(CapabilityName::Audio)?;
        if self
            .platform
            .set_default_audio_device(audio_scope_from_wit(scope), &id)
        {
            Ok(())
        } else {
            Err(format!("audio.set-default-device failed for \"{id}\""))
        }
    }

    fn airplay(&mut self) -> Result<Vec<audio::AirplayTarget>, String> {
        self.require_cap(CapabilityName::Audio)?;
        self.platform
            .airplay_targets()
            .map(|list| list.into_iter().map(airplay_to_wit).collect())
    }

    fn select_airplay(&mut self, name: String) -> Result<(), String> {
        self.require_cap(CapabilityName::Audio)?;
        self.platform.select_airplay(&name)
    }
}

impl brightness::Host for SlotState {
    fn latest(&mut self) -> brightness::Snapshot {
        if self.allowed_uses.contains(&CapabilityName::Brightness) {
            brightness_snapshot_to_wit(self.platform.brightness_snapshot())
        } else {
            brightness::Snapshot {
                displays: Vec::new(),
            }
        }
    }

    fn set(&mut self, level: f32, display: Option<String>) -> Result<(), String> {
        self.require_cap(CapabilityName::Brightness)?;
        let clamped = crate::clamp_unit(level);
        let display_id = match display {
            Some(raw) => Some(
                gary_types::DisplayId::parse(raw)
                    .map_err(|e| format!("invalid display id: {e}"))?,
            ),
            None => None,
        };
        if self.platform.set_brightness(display_id.as_ref(), clamped) {
            Ok(())
        } else {
            Err("brightness.set failed".to_owned())
        }
    }
}

impl bluetooth::Host for SlotState {
    fn latest(&mut self) -> bluetooth::Snapshot {
        if self.allowed_uses.contains(&CapabilityName::Bluetooth) {
            bluetooth_snapshot_to_wit(self.platform.bluetooth_snapshot())
        } else {
            bluetooth::Snapshot {
                available: false,
                permission: String::new(),
                power: None,
                devices: Vec::new(),
                nearby: Vec::new(),
            }
        }
    }

    fn set_power(&mut self, enabled: bool) -> Result<(), String> {
        self.require_cap(CapabilityName::Bluetooth)?;
        if self.platform.set_bluetooth_power(enabled) {
            Ok(())
        } else {
            Err("bluetooth.set-power failed".to_owned())
        }
    }

    fn discover(&mut self, enabled: bool) -> Result<(), String> {
        self.require_cap(CapabilityName::Bluetooth)?;
        self.platform.bluetooth_discover(&self.holder, enabled)
    }

    fn connect(&mut self, address: String) -> Result<(), String> {
        self.require_cap(CapabilityName::Bluetooth)?;
        self.platform.bluetooth_connect(&address).map(|_| ())
    }

    fn disconnect(&mut self, address: String) -> Result<(), String> {
        self.require_cap(CapabilityName::Bluetooth)?;
        self.platform.bluetooth_disconnect(&address).map(|_| ())
    }

    fn pair(&mut self, address: String) -> Result<(), String> {
        self.require_cap(CapabilityName::Bluetooth)?;
        self.platform.bluetooth_pair(&address).map(|_| ())
    }
}

impl battery::Host for SlotState {
    fn latest(&mut self) -> battery::Snapshot {
        battery_snapshot_to_wit(self.platform.battery_snapshot())
    }
}

impl focus::Host for SlotState {
    fn latest(&mut self) -> focus::Snapshot {
        focus_snapshot_to_wit(self.platform.focus_snapshot())
    }
}

impl now_playing::Host for SlotState {
    fn latest(&mut self) -> now_playing::Snapshot {
        if self.allowed_uses.contains(&CapabilityName::NowPlaying) {
            now_playing_snapshot_to_wit(self.platform.now_playing_snapshot())
        } else {
            None
        }
    }

    fn control(&mut self, cmd: now_playing::Command) -> Result<(), String> {
        self.require_cap(CapabilityName::NowPlaying)?;
        if self
            .platform
            .send_media_command(now_playing_command_from_wit(cmd))
        {
            Ok(())
        } else {
            Err("now-playing.control failed".to_owned())
        }
    }

    fn seek(&mut self, seconds: f64) -> Result<(), String> {
        self.require_cap(CapabilityName::NowPlaying)?;
        if !seconds.is_finite() || seconds < 0.0 {
            return Err("seek position must be a finite non-negative number".to_owned());
        }
        if self.platform.seek_media(seconds) {
            Ok(())
        } else {
            Err("now-playing.seek failed".to_owned())
        }
    }
}

impl wifi::Host for SlotState {
    fn latest(&mut self) -> wifi::Snapshot {
        if self.allowed_uses.contains(&CapabilityName::WiFi) {
            wifi_snapshot_to_wit(self.platform.wifi_snapshot())
        } else {
            wifi::Snapshot {
                radio: wifi::RadioState::Unavailable,
                location: wifi::LocationPermission::NotDetermined,
                interface_name: None,
            }
        }
    }

    fn set_power(&mut self, enabled: bool) -> Result<(), String> {
        self.require_cap(CapabilityName::WiFi)?;
        self.platform.wifi_set_power(enabled)
    }

    fn scan(&mut self) -> Result<Vec<wifi::Network>, String> {
        self.require_cap(CapabilityName::WiFi)?;
        self.platform
            .wifi_scan()
            .map(|list| list.into_iter().map(wifi_network_to_wit).collect())
    }

    fn join(&mut self, ssid: String, password: Option<String>) -> Result<(), String> {
        self.require_cap(CapabilityName::WiFi)?;
        self.platform
            .wifi_join(&ssid, password.as_deref())
            .map(|_| ())
    }

    fn forget(&mut self, ssid: String) -> Result<(), String> {
        self.require_cap(CapabilityName::WiFi)?;
        self.platform.wifi_forget(&ssid).map(|_| ())
    }
}

impl power::Host for SlotState {
    fn latest_awake(&mut self) -> power::AwakeMode {
        awake_mode_to_wit(self.awake_mode)
    }

    fn set_awake(&mut self, mode: power::AwakeMode) -> Result<(), String> {
        self.require_cap(CapabilityName::Power)?;
        let gary_mode = awake_mode_from_wit(mode);
        self.platform.set_stay_awake(gary_mode)?;
        self.awake_mode = gary_mode;
        self.commands
            .push(HostCommand::PowerAwakeChanged(gary_mode));
        Ok(())
    }

    fn execute(&mut self, action: power::Action) -> Result<(), String> {
        self.require_cap(CapabilityName::Power)?;
        self.platform.power_action(power_action_from_wit(action))
    }
}

/// Surface summon/hide/toggle is a built-in surface-slot lifecycle action,
/// distinct from `CapabilityName::Screen` (screen capture and recording).
impl screen::Host for SlotState {
    fn summon(&mut self, surface: String) {
        self.commands.push(HostCommand::ScreenSummon(surface));
    }

    fn hide(&mut self, surface: String) {
        self.commands.push(HostCommand::ScreenHide(surface));
    }

    fn toggle(&mut self, surface: String) {
        self.commands.push(HostCommand::ScreenToggle(surface));
    }
}

impl timer::Host for SlotState {
    fn after(&mut self, delay_ms: u64) -> u64 {
        let token = self.next_timer_token;
        self.next_timer_token = self.next_timer_token.saturating_add(1);
        self.commands
            .push(HostCommand::TimerAfter { token, delay_ms });
        token
    }

    fn cancel(&mut self, token: u64) {
        self.commands.push(HostCommand::TimerCancel(token));
    }
}

impl log::Host for SlotState {
    fn info(&mut self, message: String) {
        self.logs.push(LogEntry {
            level: LogLevel::Info,
            message,
        });
    }

    fn warn(&mut self, message: String) {
        self.logs.push(LogEntry {
            level: LogLevel::Warn,
            message,
        });
    }

    fn error(&mut self, message: String) {
        self.logs.push(LogEntry {
            level: LogLevel::Error,
            message,
        });
    }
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
        if let Some(dir) = cache_dir {
            std::fs::create_dir_all(dir)
                .map_err(|e| WasmError::Io(format!("create wasm cache {}: {e}", dir.display())))?;
            let abs_dir = std::fs::canonicalize(dir)
                .map_err(|e| WasmError::Io(format!("resolve wasm cache {}: {e}", dir.display())))?;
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
    ) -> Result<Self, WasmError> {
        let bytes = std::fs::read(path)
            .map_err(|e| WasmError::Io(format!("read {}: {e}", path.display())))?;
        Self::load_bytes(engine, &bytes, holder, platform, allowed_uses)
    }

    /// Compiles and instantiates raw `.wasm` component bytes safely with zero `unsafe`.
    pub fn load_bytes(
        engine: &WasmEngine,
        bytes: &[u8],
        holder: impl Into<String>,
        platform: Arc<dyn Platform>,
        allowed_uses: BTreeSet<CapabilityName>,
    ) -> Result<Self, WasmError> {
        let component = Component::from_binary(&engine.engine, bytes)
            .map_err(|e| WasmError::Compile(e.to_string()))?;
        let mut store = Store::new(
            &engine.engine,
            SlotState::new(holder.into(), platform, allowed_uses),
        );
        let plugin = Plugin::instantiate(&mut store, &component, &engine.linker)
            .map_err(|e| WasmError::Instantiate(e.to_string()))?;
        Ok(Self {
            store,
            plugin,
            tree_cache: BTreeMap::new(),
        })
    }

    /// Updates the host-tracked stay-awake mode mirrored to `power.latest-awake` and seeding.
    pub fn set_awake_mode(&mut self, mode: AwakeMode) {
        self.store.data_mut().awake_mode = mode;
    }

    /// Seeds platform snapshots allowed by `allowed_uses`, read-only OS status snapshots
    /// (`battery`, `focus`, `power-awake`), and an optional deterministic clock snapshot.
    pub fn seed_platform_topics(
        &mut self,
        clock: Option<clock::Snapshot>,
    ) -> Result<(), WasmError> {
        if let Some(c) = clock {
            self.on_topic(&events::TopicUpdate::Clock(c))?;
        }
        let (has_audio, has_brightness, has_bluetooth, has_now_playing, has_wifi, awake_mode) = {
            let data = self.store.data();
            (
                data.allowed_uses.contains(&CapabilityName::Audio),
                data.allowed_uses.contains(&CapabilityName::Brightness),
                data.allowed_uses.contains(&CapabilityName::Bluetooth),
                data.allowed_uses.contains(&CapabilityName::NowPlaying),
                data.allowed_uses.contains(&CapabilityName::WiFi),
                data.awake_mode,
            )
        };
        if has_audio {
            let audio = audio_snapshot_to_wit(self.store.data().platform.audio_snapshot());
            self.on_topic(&events::TopicUpdate::Audio(audio))?;
        }
        if has_brightness {
            let brightness =
                brightness_snapshot_to_wit(self.store.data().platform.brightness_snapshot());
            self.on_topic(&events::TopicUpdate::Brightness(brightness))?;
        }
        if has_bluetooth {
            let bluetooth =
                bluetooth_snapshot_to_wit(self.store.data().platform.bluetooth_snapshot());
            self.on_topic(&events::TopicUpdate::Bluetooth(bluetooth))?;
        }
        if has_now_playing {
            let np = now_playing_snapshot_to_wit(self.store.data().platform.now_playing_snapshot());
            self.on_topic(&events::TopicUpdate::NowPlaying(np))?;
        }
        if has_wifi {
            let wf = wifi_snapshot_to_wit(self.store.data().platform.wifi_snapshot());
            self.on_topic(&events::TopicUpdate::Wifi(wf))?;
        }
        let batt = battery_snapshot_to_wit(self.store.data().platform.battery_snapshot());
        self.on_topic(&events::TopicUpdate::Battery(batt))?;
        let foc = focus_snapshot_to_wit(self.store.data().platform.focus_snapshot());
        self.on_topic(&events::TopicUpdate::Focus(foc))?;
        self.on_topic(&events::TopicUpdate::PowerAwake(awake_mode_to_wit(
            awake_mode,
        )))?;
        Ok(())
    }

    /// Renders `surface` (returning the cached validated tree when no input events occurred).
    pub fn render(&mut self, surface: &str) -> Result<Option<ValidatedTree>, WasmError> {
        if let Some(cached) = self.tree_cache.get(surface) {
            return Ok(cached.clone());
        }
        let maybe_tree = self
            .plugin
            .gary_plugin_lifecycle()
            .call_render(&mut self.store, surface)
            .map_err(|e| WasmError::Call(e.to_string()))?;
        let validated = maybe_tree.map(ValidatedTree::parse).transpose()?;
        self.tree_cache
            .insert(surface.to_owned(), validated.clone());
        Ok(validated)
    }

    /// Verifies host-side slot state invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let data = self.store.data();
        ensure(data.next_timer_token >= 1, "WasmPluginSlot", || {
            format!("next_timer_token {} < 1", data.next_timer_token)
        })
    }

    pub fn on_topic(&mut self, update: &events::TopicUpdate) -> Result<(), WasmError> {
        self.tree_cache.clear();
        self.plugin
            .gary_plugin_lifecycle()
            .call_on_topic(&mut self.store, update)
            .map_err(|e| WasmError::Call(e.to_string()))
    }

    pub fn on_ui_event(&mut self, ev: ui::UiEvent) -> Result<(), WasmError> {
        self.tree_cache.clear();
        self.plugin
            .gary_plugin_lifecycle()
            .call_on_ui_event(&mut self.store, ev)
            .map_err(|e| WasmError::Call(e.to_string()))
    }

    pub fn on_media_key(&mut self, ev: events::MediaKeyEvent) -> Result<(), WasmError> {
        self.tree_cache.clear();
        self.plugin
            .gary_plugin_lifecycle()
            .call_on_media_key(&mut self.store, ev)
            .map_err(|e| WasmError::Call(e.to_string()))
    }

    pub fn on_surface(&mut self, ev: &events::SurfaceEvent) -> Result<(), WasmError> {
        self.tree_cache.clear();
        self.plugin
            .gary_plugin_lifecycle()
            .call_on_surface(&mut self.store, ev)
            .map_err(|e| WasmError::Call(e.to_string()))
    }

    pub fn on_timer(&mut self, token: u64) -> Result<(), WasmError> {
        self.tree_cache.clear();
        self.plugin
            .gary_plugin_lifecycle()
            .call_on_timer(&mut self.store, token)
            .map_err(|e| WasmError::Call(e.to_string()))
    }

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
}

fn validate_tree(tree: &ui::Tree) -> Result<(), WasmError> {
    if tree.nodes.is_empty() {
        return Err(WasmError::InvalidTree("ui tree has no nodes".to_owned()));
    }
    if (tree.root as usize) >= tree.nodes.len() {
        return Err(WasmError::InvalidTree(format!(
            "root node {} out of bounds (len={})",
            tree.root,
            tree.nodes.len()
        )));
    }
    let mut state = vec![0u8; tree.nodes.len()];
    let _height = validate_node(tree, tree.root, 0, &mut state)?;
    Ok(())
}

fn validate_node(
    tree: &ui::Tree,
    id: ui::NodeId,
    depth: usize,
    state: &mut [u8],
) -> Result<usize, WasmError> {
    if depth > MAX_TREE_DEPTH {
        return Err(WasmError::InvalidTree(
            "ui tree nesting exceeded depth limit".to_owned(),
        ));
    }
    let idx = id as usize;
    let Some(mark) = state.get(idx).copied() else {
        return Err(WasmError::InvalidTree(format!(
            "child node {id} out of bounds (len={})",
            tree.nodes.len()
        )));
    };
    if mark >= 2 {
        let height = (mark - 2) as usize;
        if depth + height > MAX_TREE_DEPTH {
            return Err(WasmError::InvalidTree(
                "ui tree nesting exceeded depth limit".to_owned(),
            ));
        }
        return Ok(height);
    }
    if mark == 1 {
        return Err(WasmError::InvalidTree(format!(
            "cycle detected at node {id}"
        )));
    }
    let Some(node) = tree.nodes.get(idx) else {
        return Err(WasmError::InvalidTree(format!(
            "child node {id} out of bounds (len={})",
            tree.nodes.len()
        )));
    };
    if let Some(slot) = state.get_mut(idx) {
        *slot = 1;
    }
    let mut max_child_height = 0usize;
    let mut has_child = false;
    let children: &[ui::NodeId] = match node {
        ui::Node::BarPill(p) => &p.children,
        ui::Node::Popover(p) => &p.children,
        ui::Node::OsdPill(p) => &p.children,
        ui::Node::Row(p) | ui::Node::Col(p) => &p.children,
        ui::Node::PanelHeader(p) => {
            if let Some(trailing) = p.trailing {
                max_child_height =
                    max_child_height.max(validate_node(tree, trailing, depth + 1, state)?);
                has_child = true;
            }
            &[]
        }
        ui::Node::ListRow(p) => {
            if let Some(trailing) = p.trailing {
                max_child_height =
                    max_child_height.max(validate_node(tree, trailing, depth + 1, state)?);
                has_child = true;
            }
            &[]
        }
        ui::Node::SectionLabel(_)
        | ui::Node::Hairline
        | ui::Node::Slider(_)
        | ui::Node::ToggleSwitch(_)
        | ui::Node::IconButton(_)
        | ui::Node::ProgressTrack(_)
        | ui::Node::EmptyState(_)
        | ui::Node::Segmented(_)
        | ui::Node::Symbol(_)
        | ui::Node::Label(_)
        | ui::Node::Spacer => &[],
    };
    for child in children {
        max_child_height = max_child_height.max(validate_node(tree, *child, depth + 1, state)?);
        has_child = true;
    }
    let height = if has_child { max_child_height + 1 } else { 0 };
    if let Some(slot) = state.get_mut(idx) {
        *slot = 2u8.saturating_add(height as u8);
    }
    Ok(height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    #[test]
    fn validate_tree_accepts_valid_and_rejects_bad_trees() {
        let valid = ui::Tree {
            nodes: vec![
                ui::Node::Hairline,
                ui::Node::Popover(ui::PopoverProps {
                    width: 240.0,
                    animate: false,
                    children: vec![0],
                }),
            ],
            root: 1,
        };
        assert!(validate_tree(&valid).is_ok());

        let bad_root = ui::Tree {
            nodes: vec![ui::Node::Hairline],
            root: 9,
        };
        assert!(validate_tree(&bad_root).is_err());

        let bad_child = ui::Tree {
            nodes: vec![ui::Node::Row(ui::StackProps {
                gap: 4.0,
                align: None,
                justify: None,
                children: vec![5],
            })],
            root: 0,
        };
        assert!(validate_tree(&bad_child).is_err());

        let cyclic = ui::Tree {
            nodes: vec![ui::Node::Col(ui::StackProps {
                gap: 4.0,
                align: None,
                justify: None,
                children: vec![0],
            })],
            root: 0,
        };
        assert!(validate_tree(&cyclic).is_err());

        let mut deep_nodes = Vec::with_capacity(MAX_TREE_DEPTH + 2);
        deep_nodes.push(ui::Node::Hairline);
        for i in 0..=MAX_TREE_DEPTH {
            deep_nodes.push(ui::Node::Col(ui::StackProps {
                gap: 0.0,
                align: None,
                justify: None,
                children: vec![i as u32],
            }));
        }
        let too_deep = ui::Tree {
            root: (deep_nodes.len() - 1) as u32,
            nodes: deep_nodes,
        };
        assert!(validate_tree(&too_deep).is_err());

        let mut dag_nodes = vec![ui::Node::Hairline];
        for i in 0..10 {
            dag_nodes.push(ui::Node::Col(ui::StackProps {
                gap: 0.0,
                align: None,
                justify: None,
                children: vec![i as u32],
            }));
        }
        let shared = 10u32;
        for i in 0..56 {
            let child = if i == 0 {
                shared
            } else {
                (dag_nodes.len() - 1) as u32
            };
            dag_nodes.push(ui::Node::Col(ui::StackProps {
                gap: 0.0,
                align: None,
                justify: None,
                children: vec![child],
            }));
        }
        let deep_tail = (dag_nodes.len() - 1) as u32;
        dag_nodes.push(ui::Node::Col(ui::StackProps {
            gap: 0.0,
            align: None,
            justify: None,
            children: vec![shared, deep_tail],
        }));
        let dag_too_deep = ui::Tree {
            root: (dag_nodes.len() - 1) as u32,
            nodes: dag_nodes,
        };
        assert!(validate_tree(&dag_too_deep).is_err());
    }

    #[tear_pbt::test]
    fn format_utc_clock_never_panics_and_formats_bounds() {
        property(gens::i64_range(-10_000_000..=10_000_000), |_cx, unix| {
            let formatted = format_utc_clock(unix, "%H:%M:%S");
            let parts: Vec<&str> = formatted.split(':').collect();
            prop_assert_eq!(parts.len(), 3);
            let h: u32 = parts[0].parse().expect("hour");
            let m: u32 = parts[1].parse().expect("minute");
            let s: u32 = parts[2].parse().expect("second");
            prop_assert!(h < 24 && m < 60 && s < 60);
        })
        .check();
    }
}
