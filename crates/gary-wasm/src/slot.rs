//! Wasmtime Component Model engine, capability-gated host traits, and per-slot plugin instance.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use gary_types::{CapabilityName, InvariantViolation, Platform, ensure};
use wasmtime::component::{Component, HasSelf, Linker, ResourceTable};
use wasmtime::{Cache, CacheConfig, Config, Engine, Store};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

use crate::convert::{
    airplay_to_wit, audio_scope_from_wit, audio_snapshot_to_wit, bluetooth_snapshot_to_wit,
    brightness_snapshot_to_wit,
};
use crate::error::WasmError;

wasmtime::component::bindgen!({
    path: "../../wit",
    world: "plugin",
});

use gary::plugin::{audio, bluetooth, brightness, clock, events, log, screen, timer, ui};

/// Host command emitted by a Wasm plugin and queued for the shell driver to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostCommand {
    ScreenSummon(String),
    ScreenHide(String),
    ScreenToggle(String),
    TimerAfter { token: u64, delay_ms: u64 },
    TimerCancel(u64),
}

struct SlotState {
    wasi: WasiCtx,
    table: ResourceTable,
    platform: Arc<dyn Platform>,
    allowed_uses: BTreeSet<CapabilityName>,
    holder: String,
    commands: Vec<HostCommand>,
    next_timer_token: u64,
    logs: Vec<String>,
    error_logs: Vec<String>,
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
            holder,
            commands: Vec::new(),
            next_timer_token: 1,
            logs: Vec::new(),
            error_logs: Vec::new(),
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
        audio_snapshot_to_wit(self.platform.audio_snapshot())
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
        brightness_snapshot_to_wit(self.platform.brightness_snapshot())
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
        bluetooth_snapshot_to_wit(self.platform.bluetooth_snapshot())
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
        self.logs.push(format!("INFO: {message}"));
    }

    fn warn(&mut self, message: String) {
        self.logs.push(format!("WARN: {message}"));
    }

    fn error(&mut self, message: String) {
        self.logs.push(format!("ERROR: {message}"));
        self.error_logs.push(message);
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
        Ok(Self { store, plugin })
    }

    /// Seeds current platform snapshots (and an optional deterministic clock snapshot).
    pub fn seed_platform_topics(
        &mut self,
        clock: Option<clock::Snapshot>,
    ) -> Result<(), WasmError> {
        if let Some(c) = clock {
            self.on_topic(&events::TopicUpdate::Clock(c))?;
        }
        let audio = audio_snapshot_to_wit(self.store.data().platform.audio_snapshot());
        self.on_topic(&events::TopicUpdate::Audio(audio))?;
        let brightness =
            brightness_snapshot_to_wit(self.store.data().platform.brightness_snapshot());
        self.on_topic(&events::TopicUpdate::Brightness(brightness))?;
        let bluetooth = bluetooth_snapshot_to_wit(self.store.data().platform.bluetooth_snapshot());
        self.on_topic(&events::TopicUpdate::Bluetooth(bluetooth))?;
        Ok(())
    }

    /// Renders `surface` and validates node bounds and acyclicity.
    pub fn render(&mut self, surface: &str) -> Result<Option<ui::Tree>, WasmError> {
        let maybe_tree = self
            .plugin
            .gary_plugin_lifecycle()
            .call_render(&mut self.store, surface)
            .map_err(|e| WasmError::Call(e.to_string()))?;
        if let Some(ref tree) = maybe_tree {
            validate_tree(tree)?;
        }
        Ok(maybe_tree)
    }

    /// Verifies host-side slot state invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let data = self.store.data();
        ensure(data.next_timer_token >= 1, "WasmPluginSlot", || {
            format!("next_timer_token {} < 1", data.next_timer_token)
        })?;
        ensure(
            data.error_logs.len() <= data.logs.len(),
            "WasmPluginSlot",
            || {
                format!(
                    "error_logs ({}) exceeds logs ({})",
                    data.error_logs.len(),
                    data.logs.len()
                )
            },
        )?;
        Ok(())
    }

    pub fn on_topic(&mut self, update: &events::TopicUpdate) -> Result<(), WasmError> {
        self.plugin
            .gary_plugin_lifecycle()
            .call_on_topic(&mut self.store, update)
            .map_err(|e| WasmError::Call(e.to_string()))
    }

    pub fn on_ui_event(&mut self, ev: ui::UiEvent) -> Result<(), WasmError> {
        self.plugin
            .gary_plugin_lifecycle()
            .call_on_ui_event(&mut self.store, ev)
            .map_err(|e| WasmError::Call(e.to_string()))
    }

    pub fn on_media_key(&mut self, ev: events::MediaKeyEvent) -> Result<(), WasmError> {
        self.plugin
            .gary_plugin_lifecycle()
            .call_on_media_key(&mut self.store, ev)
            .map_err(|e| WasmError::Call(e.to_string()))
    }

    pub fn on_surface(&mut self, ev: &events::SurfaceEvent) -> Result<(), WasmError> {
        self.plugin
            .gary_plugin_lifecycle()
            .call_on_surface(&mut self.store, ev)
            .map_err(|e| WasmError::Call(e.to_string()))
    }

    pub fn on_timer(&mut self, token: u64) -> Result<(), WasmError> {
        self.plugin
            .gary_plugin_lifecycle()
            .call_on_timer(&mut self.store, token)
            .map_err(|e| WasmError::Call(e.to_string()))
    }

    pub fn drain_commands(&mut self) -> Vec<HostCommand> {
        std::mem::take(&mut self.store.data_mut().commands)
    }

    /// Drains all buffered log lines and clears `error_logs` to preserve `error_logs.len() <= logs.len()`.
    pub fn drain_logs(&mut self) -> Vec<String> {
        let data = self.store.data_mut();
        data.error_logs.clear();
        std::mem::take(&mut data.logs)
    }

    #[must_use]
    pub fn error_logs(&self) -> &[String] {
        &self.store.data().error_logs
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
    let mut visiting = BTreeSet::new();
    let mut visited = BTreeSet::new();
    validate_node(tree, tree.root, &mut visiting, &mut visited)
}

fn validate_node(
    tree: &ui::Tree,
    id: ui::NodeId,
    visiting: &mut BTreeSet<ui::NodeId>,
    visited: &mut BTreeSet<ui::NodeId>,
) -> Result<(), WasmError> {
    if visited.contains(&id) {
        return Ok(());
    }
    if !visiting.insert(id) {
        return Err(WasmError::InvalidTree(format!(
            "cycle detected at node {id}"
        )));
    }
    let Some(node) = tree.nodes.get(id as usize) else {
        return Err(WasmError::InvalidTree(format!(
            "child node {id} out of bounds (len={})",
            tree.nodes.len()
        )));
    };
    let children: &[ui::NodeId] = match node {
        ui::Node::BarPill(p) => &p.children,
        ui::Node::Popover(p) => &p.children,
        ui::Node::OsdPill(p) => &p.children,
        ui::Node::Row(p) | ui::Node::Col(p) => &p.children,
        ui::Node::PanelHeader(p) => {
            if let Some(trailing) = p.trailing {
                validate_node(tree, trailing, visiting, visited)?;
            }
            &[]
        }
        ui::Node::ListRow(p) => {
            if let Some(trailing) = p.trailing {
                validate_node(tree, trailing, visiting, visited)?;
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
        | ui::Node::Symbol(_)
        | ui::Node::Label(_)
        | ui::Node::Spacer => &[],
    };
    for child in children {
        validate_node(tree, *child, visiting, visited)?;
    }
    visiting.remove(&id);
    visited.insert(id);
    Ok(())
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
