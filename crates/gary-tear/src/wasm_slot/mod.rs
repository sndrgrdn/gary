mod actions;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use gary_config::{Palette, Theme};
use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{DisplayId, DisplayInfo, NotchRange, Platform, Rect};
use gary_ui::ThemeTokens;
use gary_wasm::{
    HostCommand, WasmEngine, WasmPluginSlot, render_tree_to_el,
    wit::{bluetooth, brightness, clock, events, ui},
};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use self::actions::{PluginTarget, SlotOp, WasmSlotAction, build_audio_snapshot, op_choices};

struct LoadedFixtures {
    engine: WasmEngine,
    bytes: BTreeMap<PluginTarget, Vec<u8>>,
}

static FIXTURES: OnceLock<Result<LoadedFixtures, String>> = OnceLock::new();

fn candidate_paths(plugin: PluginTarget, env_dir: Option<&Path>) -> Vec<PathBuf> {
    let name = plugin.name();
    if let Some(dir) = env_dir {
        return vec![
            dir.join(format!("gary_plugin_{name}.wasm")),
            dir.join(format!("sndrgrdn.{name}")).join("plugin.wasm"),
            dir.join(format!("{name}.wasm")),
        ];
    }
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    vec![
        manifest_dir.join(format!(
            "../../tmp/gary-rust-sdk/target/wasm32-wasip2/release/gary_plugin_{name}.wasm"
        )),
        manifest_dir.join(format!("../../../gary-plugins/sndrgrdn.{name}/plugin.wasm")),
    ]
}

fn load_fixtures() -> Result<&'static LoadedFixtures, Failure> {
    let cached = FIXTURES.get_or_init(|| {
        #[expect(
            clippy::disallowed_methods,
            reason = "tear harness reads optional wasm fixture directory override from env"
        )]
        let env_dir = std::env::var_os("GARY_TEAR_WASM_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let engine = WasmEngine::new().map_err(|e| format!("WasmEngine::new: {e}"))?;
        let mut bytes = BTreeMap::new();
        for plugin in PluginTarget::ALL {
            let candidates = candidate_paths(plugin, env_dir.as_deref());
            let Some(found) = candidates.iter().find(|p| p.is_file()) else {
                let tried: Vec<String> =
                    candidates.iter().map(|p| p.display().to_string()).collect();
                return Err(format!(
                    "missing .wasm fixture for {}: tried {}",
                    plugin.name(),
                    tried.join(", ")
                ));
            };
            let raw = std::fs::read(found).map_err(|e| format!("read {}: {e}", found.display()))?;
            bytes.insert(plugin, raw);
        }
        Ok(LoadedFixtures { engine, bytes })
    });
    cached
        .as_ref()
        .map_err(|msg| Failure::assert("wasm-fixture", msg.clone()))
}

#[derive(Default)]
struct HarvestedActions {
    press: BTreeSet<u32>,
    middle_press: BTreeSet<u32>,
    scroll: BTreeSet<u32>,
    toggle: BTreeSet<u32>,
    change: BTreeSet<u32>,
    all: BTreeSet<u32>,
}

impl HarvestedActions {
    fn harvest(&mut self, tree: &ui::Tree) {
        let mut add = |set: &mut BTreeSet<u32>, opt: Option<u32>| {
            if let Some(id) = opt {
                set.insert(id);
                self.all.insert(id);
            }
        };
        for node in &tree.nodes {
            match node {
                ui::Node::BarPill(p) => {
                    add(&mut self.press, p.on_press);
                    add(&mut self.middle_press, p.on_middle_press);
                    add(&mut self.scroll, p.on_scroll);
                }
                ui::Node::ListRow(p) => add(&mut self.press, p.on_press),
                ui::Node::IconButton(p) => add(&mut self.press, p.on_press),
                ui::Node::EmptyState(p) => add(&mut self.press, p.on_action),
                ui::Node::Slider(p) => add(&mut self.change, p.on_change),
                ui::Node::ToggleSwitch(p) => add(&mut self.toggle, p.on_toggle),
                ui::Node::Popover(_)
                | ui::Node::OsdPill(_)
                | ui::Node::PanelHeader(_)
                | ui::Node::SectionLabel(_)
                | ui::Node::Hairline
                | ui::Node::ProgressTrack(_)
                | ui::Node::Symbol(_)
                | ui::Node::Label(_)
                | ui::Node::Row(_)
                | ui::Node::Col(_)
                | ui::Node::Spacer => {}
            }
        }
    }

    fn pick(set: &BTreeSet<u32>, fallback: &BTreeSet<u32>, selector: u32) -> Option<u32> {
        let source = if set.is_empty() { fallback } else { set };
        if source.is_empty() {
            return None;
        }
        source
            .iter()
            .nth((selector as usize) % source.len())
            .copied()
    }
}

struct ProtectedBaseline {
    brightness: Option<f32>,
    audio_volume: Option<f32>,
    audio_muted: Option<bool>,
    bluetooth_power: Option<bool>,
}

struct ManagedSlot {
    plugin: PluginTarget,
    granted: bool,
    slot: WasmPluginSlot,
    fake: Arc<FakePlatform>,
    baseline: ProtectedBaseline,
    scheduled_tokens: Vec<u64>,
    actions: HarvestedActions,
}

impl ManagedSlot {
    fn open(
        fixtures: &LoadedFixtures,
        plugin: PluginTarget,
        granted: bool,
    ) -> Result<Self, Failure> {
        let Some(bytes) = fixtures.bytes.get(&plugin) else {
            return Err(Failure::assert(
                "wasm-fixture",
                format!("missing bytes for {}", plugin.name()),
            ));
        };
        let fake = Arc::new(FakePlatform::new());
        let display_id = DisplayId::parse("builtin-display")
            .map_err(|e| Failure::assert("display-id", e.to_string()))?;
        let notch = NotchRange::new(656.0, 856.0)
            .ok_or_else(|| Failure::assert("notch", "invalid notch range"))?;
        fake.set_displays(vec![DisplayInfo {
            id: display_id,
            index: 0,
            frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
            band: 38.0,
            notch: Some(notch),
            refresh_rate: 120,
        }]);
        let audio_out = fake.audio_snapshot().output;
        let baseline = ProtectedBaseline {
            brightness: fake.get_brightness(None),
            audio_volume: audio_out.as_ref().and_then(|o| o.volume),
            audio_muted: audio_out.as_ref().and_then(|o| o.muted),
            bluetooth_power: fake.bluetooth_snapshot().power,
        };
        let allowed_uses = if granted {
            plugin.granted_caps()
        } else {
            BTreeSet::new()
        };
        let platform: Arc<dyn Platform> = fake.clone();
        let holder = plugin.holder_id(granted);
        let mut slot =
            WasmPluginSlot::load_bytes(&fixtures.engine, bytes, holder, platform, allowed_uses)
                .map_err(|e| Failure::assert("wasm-load", format!("{holder}: {e}")))?;
        slot.seed_platform_topics(Some(clock::Snapshot {
            unix: 1_700_000_000,
            hour: 9,
            minute: 41,
            second: 0,
            text: "09:41".to_owned(),
            formatted: "09:41".to_owned(),
        }))
        .map_err(|e| Failure::assert("wasm-seed", format!("{holder}: {e}")))?;
        drop(slot.drain_commands());
        drop(fake.take_mutations());
        Ok(Self {
            plugin,
            granted,
            slot,
            fake,
            baseline,
            scheduled_tokens: Vec::new(),
            actions: HarvestedActions::default(),
        })
    }

    fn verify_invariants(&self) -> Result<(), Failure> {
        let holder = self.plugin.holder_id(self.granted);
        self.slot
            .check_invariants()
            .map_err(|v| Failure::assert("slot-invariants", format!("{holder}: {v}")))?;
        self.fake
            .check_invariants()
            .map_err(|v| Failure::assert("fake-invariants", format!("{holder}: {v}")))?;
        if !self.granted {
            for mutation in self.fake.take_mutations() {
                if is_protected_mutation(&mutation) {
                    return Err(Failure::assert(
                        "denied-cap-mutated-platform",
                        format!("{holder} executed protected mutation {mutation:?}"),
                    ));
                }
            }
            let cur_brightness = self.fake.get_brightness(None);
            if cur_brightness != self.baseline.brightness {
                return Err(Failure::mismatch(
                    "denied-cap-brightness-changed",
                    self.baseline.brightness,
                    cur_brightness,
                ));
            }
            let cur_out = self.fake.audio_snapshot().output;
            let cur_vol = cur_out.as_ref().and_then(|o| o.volume);
            let cur_muted = cur_out.as_ref().and_then(|o| o.muted);
            if cur_vol != self.baseline.audio_volume || cur_muted != self.baseline.audio_muted {
                return Err(Failure::assert(
                    "denied-cap-audio-changed",
                    format!(
                        "{holder} changed audio from ({:?}, {:?}) to ({cur_vol:?}, {cur_muted:?})",
                        self.baseline.audio_volume, self.baseline.audio_muted
                    ),
                ));
            }
            let cur_bt = self.fake.bluetooth_snapshot().power;
            if cur_bt != self.baseline.bluetooth_power {
                return Err(Failure::mismatch(
                    "denied-cap-bluetooth-changed",
                    self.baseline.bluetooth_power,
                    cur_bt,
                ));
            }
        }
        Ok(())
    }

    fn resolve_action(&self, use_known: bool, fallback: u32, set: &BTreeSet<u32>) -> u32 {
        if use_known {
            HarvestedActions::pick(set, &self.actions.all, fallback).unwrap_or(fallback)
        } else {
            fallback
        }
    }
}

fn is_protected_mutation(mutation: &FakeMutation) -> bool {
    matches!(
        mutation,
        FakeMutation::SetAudioVolume(..)
            | FakeMutation::SetAudioMuted(..)
            | FakeMutation::SetDefaultAudioDevice(..)
            | FakeMutation::SelectAirPlay(..)
            | FakeMutation::SetAppVolume(..)
            | FakeMutation::SetEqualizer(..)
            | FakeMutation::SetBrightness(..)
            | FakeMutation::SetBluetoothPower(..)
            | FakeMutation::BluetoothConnect(..)
            | FakeMutation::BluetoothDisconnect(..)
            | FakeMutation::BluetoothDiscover(..)
            | FakeMutation::BluetoothPair(..)
    )
}

pub struct WasmSlotApp {
    slots: BTreeMap<(PluginTarget, bool), ManagedSlot>,
    tokens: ThemeTokens,
    steps: u64,
}

impl WasmSlotApp {
    fn open() -> Result<Self, Failure> {
        let fixtures = load_fixtures()?;
        let mut slots = BTreeMap::new();
        for plugin in PluginTarget::ALL {
            for granted in [true, false] {
                slots.insert(
                    (plugin, granted),
                    ManagedSlot::open(fixtures, plugin, granted)?,
                );
            }
        }
        let tokens = ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()));
        Ok(Self {
            slots,
            tokens,
            steps: 0,
        })
    }

    fn apply(&mut self, action: WasmSlotAction) -> Result<Value, Failure> {
        self.steps = self.steps.saturating_add(1);
        let holder = action.plugin.holder_id(action.granted);
        let Some(managed) = self.slots.get_mut(&(action.plugin, action.granted)) else {
            return Err(Failure::assert("missing-slot", holder));
        };
        let err =
            |tag: &str, e: gary_wasm::WasmError| Failure::assert(tag, format!("{holder}: {e}"));
        let reply = match action.op {
            SlotOp::TopicClock {
                unix,
                hour,
                minute,
                second,
                formatted,
            } => {
                managed
                    .slot
                    .on_topic(&events::TopicUpdate::Clock(clock::Snapshot {
                        unix,
                        hour,
                        minute,
                        second,
                        text: formatted.clone(),
                        formatted,
                    }))
                    .map_err(|e| err("on-topic-clock", e))?;
                json!({ "op": "topic_clock" })
            }
            SlotOp::TopicAudio {
                volume,
                has_level,
                muted,
                has_output,
                has_input,
                transport,
            } => {
                let snap = build_audio_snapshot(
                    volume, has_level, muted, has_output, has_input, &transport,
                );
                managed
                    .slot
                    .on_topic(&events::TopicUpdate::Audio(snap))
                    .map_err(|e| err("on-topic-audio", e))?;
                json!({ "op": "topic_audio" })
            }
            SlotOp::TopicBrightness {
                level,
                has_value,
                builtin,
                display_id,
            } => {
                managed
                    .slot
                    .on_topic(&events::TopicUpdate::Brightness(brightness::Snapshot {
                        displays: vec![brightness::DisplayLevel {
                            id: display_id,
                            builtin,
                            brightness: has_value.then_some(level.value()),
                            control: has_value.then(|| "displayservices".to_owned()),
                        }],
                    }))
                    .map_err(|e| err("on-topic-brightness", e))?;
                json!({ "op": "topic_brightness" })
            }
            SlotOp::TopicBluetooth {
                available,
                power,
                battery,
            } => {
                managed
                    .slot
                    .on_topic(&events::TopicUpdate::Bluetooth(bluetooth::Snapshot {
                        available,
                        permission: "allowed".to_owned(),
                        power,
                        devices: vec![bluetooth::Device {
                            address: "aa-bb-cc-dd-ee-ff".to_owned(),
                            name: Some("AirPods Pro".to_owned()),
                            connected: power.unwrap_or(false),
                            battery,
                        }],
                        nearby: Vec::new(),
                    }))
                    .map_err(|e| err("on-topic-bluetooth", e))?;
                json!({ "op": "topic_bluetooth" })
            }
            SlotOp::MediaKey {
                key,
                down,
                shift,
                control,
                option,
                command,
            } => {
                let mut modifiers = events::Modifiers::empty();
                for (on, flag) in [
                    (shift, events::Modifiers::SHIFT),
                    (control, events::Modifiers::CONTROL),
                    (option, events::Modifiers::OPTION),
                    (command, events::Modifiers::COMMAND),
                ] {
                    if on {
                        modifiers |= flag;
                    }
                }
                managed
                    .slot
                    .on_media_key(events::MediaKeyEvent {
                        key: key.to_wit(),
                        down,
                        modifiers,
                    })
                    .map_err(|e| err("on-media-key", e))?;
                json!({ "op": "media_key" })
            }
            SlotOp::Surface { opened, name } => {
                let ev = if opened {
                    events::SurfaceEvent::Opened(name)
                } else {
                    events::SurfaceEvent::Closed(name)
                };
                managed
                    .slot
                    .on_surface(&ev)
                    .map_err(|e| err("on-surface", e))?;
                json!({ "op": "surface" })
            }
            SlotOp::UiPress { use_known, action } => {
                let id = managed.resolve_action(use_known, action, &managed.actions.press);
                managed
                    .slot
                    .on_ui_event(ui::UiEvent::Press(id))
                    .map_err(|e| err("on-ui-press", e))?;
                json!({ "op": "ui_press", "action": id })
            }
            SlotOp::UiMiddlePress { use_known, action } => {
                let id = managed.resolve_action(use_known, action, &managed.actions.middle_press);
                managed
                    .slot
                    .on_ui_event(ui::UiEvent::MiddlePress(id))
                    .map_err(|e| err("on-ui-middle-press", e))?;
                json!({ "op": "ui_middle_press", "action": id })
            }
            SlotOp::UiScroll {
                use_known,
                action,
                dy,
            } => {
                let id = managed.resolve_action(use_known, action, &managed.actions.scroll);
                managed
                    .slot
                    .on_ui_event(ui::UiEvent::Scroll(ui::ScrollEvent {
                        action: id,
                        dy: dy.value(),
                    }))
                    .map_err(|e| err("on-ui-scroll", e))?;
                json!({ "op": "ui_scroll", "action": id })
            }
            SlotOp::UiToggle {
                use_known,
                action,
                checked,
            } => {
                let id = managed.resolve_action(use_known, action, &managed.actions.toggle);
                managed
                    .slot
                    .on_ui_event(ui::UiEvent::Toggle(ui::ToggleEvent {
                        action: id,
                        checked,
                    }))
                    .map_err(|e| err("on-ui-toggle", e))?;
                json!({ "op": "ui_toggle", "action": id })
            }
            SlotOp::UiChange {
                use_known,
                action,
                value,
            } => {
                let id = managed.resolve_action(use_known, action, &managed.actions.change);
                managed
                    .slot
                    .on_ui_event(ui::UiEvent::Change(ui::ChangeEvent {
                        action: id,
                        value: value.value(),
                    }))
                    .map_err(|e| err("on-ui-change", e))?;
                json!({ "op": "ui_change", "action": id })
            }
            SlotOp::Timer {
                use_scheduled,
                token,
            } => {
                let chosen = if use_scheduled && !managed.scheduled_tokens.is_empty() {
                    managed
                        .scheduled_tokens
                        .remove((token as usize) % managed.scheduled_tokens.len())
                } else {
                    token
                };
                managed
                    .slot
                    .on_timer(chosen)
                    .map_err(|e| err("on-timer", e))?;
                json!({ "op": "timer", "token": chosen })
            }
            SlotOp::Render { surface } => {
                let maybe_tree = managed
                    .slot
                    .render(&surface)
                    .map_err(|e| Failure::assert("render", format!("{holder}/{surface}: {e}")))?;
                let rendered = if let Some(tree) = maybe_tree {
                    managed.actions.harvest(&tree);
                    render_tree_to_el(&self.tokens, &tree).map_err(|e| {
                        Failure::assert("render-tree-to-el", format!("{holder}/{surface}: {e}"))
                    })?;
                    true
                } else {
                    false
                };
                json!({ "op": "render", "surface": surface, "rendered": rendered })
            }
            SlotOp::DrainCommands => {
                let cmds = managed.slot.drain_commands();
                let count = cmds.len();
                for cmd in cmds {
                    if let HostCommand::TimerAfter { token, .. } = cmd {
                        managed.scheduled_tokens.push(token);
                    }
                }
                json!({ "op": "drain_commands", "count": count })
            }
            SlotOp::DrainLogs => {
                let logs = managed.slot.drain_logs();
                if !managed.slot.error_logs().is_empty() {
                    return Err(Failure::assert(
                        "drain-logs-retained-errors",
                        format!("{holder} kept error_logs after drain_logs"),
                    ));
                }
                json!({ "op": "drain_logs", "count": logs.len() })
            }
        };
        managed.verify_invariants()?;
        Ok(reply)
    }

    fn verify_all(&self) -> Result<(), Failure> {
        for managed in self.slots.values() {
            managed.verify_invariants()?;
        }
        Ok(())
    }
}

struct WasmSlotHost;

impl Host for WasmSlotHost {
    type App = WasmSlotApp;
    type Action = WasmSlotAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<WasmSlotApp, Failure> {
        WasmSlotApp::open()
    }

    fn act(
        &self,
        app: &mut WasmSlotApp,
        action: WasmSlotAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &WasmSlotApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({ "steps": app.steps, "slots": app.slots.len() }))
    }
}

pub struct WasmSlotTest;

impl Test for WasmSlotTest {
    type State = ();
    type Action = WasmSlotAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "wasm-slot".to_owned(),
            description: Some(
                "Real WasmPluginSlot components (audio, osd, clock) under granted and denied capabilities with hostile topics, UI events, media keys, timers, and lowering"
                    .to_owned(),
            ),
            max_steps: Some(24),
            bug: None,
            services: None,
            hosts: vec!["wasm".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("wasm", WasmSlotHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<WasmSlotAction>> {
        let mut out = Vec::new();
        for plugin in PluginTarget::ALL {
            for granted in [true, false] {
                for (weight, op) in op_choices() {
                    out.push(
                        Choice::exact(WasmSlotAction {
                            plugin,
                            granted,
                            op,
                        })
                        .weight(weight),
                    );
                }
            }
        }
        out
    }

    fn act(&self, w: &mut World<'_, ()>, action: WasmSlotAction) -> Result<(), Failure> {
        w.send("wasm", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        w.app::<WasmSlotApp>("wasm").verify_all()
    }
}
