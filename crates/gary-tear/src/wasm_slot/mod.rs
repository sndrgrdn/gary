mod actions;
mod slot;
mod topics;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::{Palette, Theme};
use gary_types::Platform;
use gary_ui::ThemeTokens;
use gary_wasm::wit::{events, ui};
use gary_wasm::{RenderOptions, WasmEngine, WasmError, WasmPluginSlot, render_tree_to_el};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use self::actions::{ReloadKind, SlotOp, SlotProfile, WasmSlotAction, op_choices};
use self::slot::{ActionCategory, ManagedSlot, check_guest_call, check_render_coherence};
use self::topics::{
    build_airplay_update, build_audio_update, build_battery_update, build_bluetooth_update,
    build_brightness_update, build_clock_update, build_focus_update, build_now_playing_update,
    build_power_awake_update, build_wifi_scan_update, build_wifi_update,
};

const TRAP_SURFACE: &str = "__gary_test_trap__";

static NEXT_CACHE_ID: AtomicU64 = AtomicU64::new(1);

struct TempCacheDir {
    path: PathBuf,
}

impl TempCacheDir {
    fn new() -> Self {
        let id = NEXT_CACHE_ID.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("gary-tear-wasm-slot-{}-{id}", std::process::id()));
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempCacheDir {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.path));
    }
}

fn probe_wasm_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/wasm-probe/probe.wasm")
}

pub struct WasmSlotApp {
    slots: BTreeMap<SlotProfile, ManagedSlot>,
    engine: WasmEngine,
    probe_bytes: Vec<u8>,
    tokens: ThemeTokens,
    steps: u64,
    _cache_dir: TempCacheDir,
}

impl WasmSlotApp {
    fn open() -> Result<Self, Failure> {
        let probe_path = probe_wasm_path();
        let probe_bytes = std::fs::read(&probe_path).map_err(|e| {
            Failure::assert(
                "wasm-probe-fixture",
                format!("read {}: {e}", probe_path.display()),
            )
        })?;
        let cache_dir = TempCacheDir::new();
        let engine = WasmEngine::with_cache_dir(Some(cache_dir.path()))
            .map_err(|e| Failure::assert("wasm-engine", format!("WasmEngine: {e}")))?;
        let mut slots = BTreeMap::new();
        for profile in SlotProfile::ALL {
            slots.insert(profile, ManagedSlot::open(&engine, &probe_bytes, profile)?);
        }
        let tokens = ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()));
        Ok(Self {
            slots,
            engine,
            probe_bytes,
            tokens,
            steps: 0,
            _cache_dir: cache_dir,
        })
    }

    fn apply_topic(
        managed: &mut ManagedSlot,
        tag: &str,
        op_name: &str,
        update: events::TopicUpdate,
    ) -> Result<Value, Failure> {
        let was_trapped = managed.slot.is_trapped();
        managed.invalidate_render_cache();
        let res = managed.slot.on_topic_wit(&update);
        let ran = check_guest_call(
            managed.holder(),
            tag,
            was_trapped,
            managed.slot.is_trapped(),
            res,
        )?
        .is_some();
        Ok(json!({ "op": op_name, "ran": ran }))
    }

    fn apply_ui_event(
        managed: &mut ManagedSlot,
        tag: &str,
        op_name: &str,
        category: ActionCategory,
        use_known: bool,
        selector: u32,
        build: impl FnOnce(u32) -> ui::UiEvent,
    ) -> Result<Value, Failure> {
        let id = managed.resolve_action(category, use_known, selector);
        let was_trapped = managed.slot.is_trapped();
        managed.invalidate_render_cache();
        let res = managed.slot.on_ui_event(build(id));
        let ran = check_guest_call(
            managed.holder(),
            tag,
            was_trapped,
            managed.slot.is_trapped(),
            res,
        )?
        .is_some();
        Ok(json!({ "op": op_name, "action": id, "ran": ran }))
    }

    fn apply_render(
        tokens: &ThemeTokens,
        managed: &mut ManagedSlot,
        surface: String,
    ) -> Result<Value, Failure> {
        let holder = managed.holder();
        let was_trapped = managed.slot.is_trapped();
        let first_res = managed.slot.render(&surface);
        let Some(first) = check_guest_call(
            holder,
            "render",
            was_trapped,
            managed.slot.is_trapped(),
            first_res,
        )?
        else {
            return Ok(json!({ "op": "render", "surface": surface, "trapped": true }));
        };
        if let Some(prev) = managed.cached_renders.get(&surface) {
            check_render_coherence(holder, &surface, prev, &first)?;
        }
        let second = managed
            .slot
            .render(&surface)
            .map_err(|e| Failure::assert("render-repeat", format!("{holder}/{surface}: {e}")))?;
        check_render_coherence(holder, &surface, &first, &second)?;
        managed
            .cached_renders
            .insert(surface.clone(), first.clone());
        let rendered = if let Some(tree) = first {
            tree.check_invariants().map_err(|v| {
                Failure::assert(
                    "validated-tree-invariants",
                    format!("{holder}/{surface}: {v}"),
                )
            })?;
            managed.actions.harvest(&tree);
            let sink = Rc::new(|_ev: ui::UiEvent| {});
            let _el = render_tree_to_el(
                tokens,
                &tree,
                RenderOptions::new().with_on_event(Some(sink)),
            );
            true
        } else {
            false
        };
        Ok(json!({ "op": "render", "surface": surface, "rendered": rendered }))
    }

    fn apply_reload(
        engine: &WasmEngine,
        probe_bytes: &[u8],
        managed: &mut ManagedSlot,
        kind: ReloadKind,
    ) -> Result<Value, Failure> {
        let holder = managed.holder();
        match kind {
            ReloadKind::Valid => {
                managed.reload_valid(engine, probe_bytes)?;
                Ok(json!({ "op": "reload", "kind": "valid" }))
            }
            ReloadKind::EmptyBytes | ReloadKind::GarbageBytes | ReloadKind::TruncatedWasm => {
                let was_trapped = managed.slot.is_trapped();
                let bad_bytes: &[u8] = match kind {
                    ReloadKind::Valid => probe_bytes,
                    ReloadKind::EmptyBytes => &[],
                    ReloadKind::GarbageBytes => b"not a valid wasm component",
                    ReloadKind::TruncatedWasm => {
                        let len = probe_bytes.len().min(64);
                        probe_bytes.get(..len).unwrap_or(&[])
                    }
                };
                let platform: Arc<dyn Platform> = managed.fake.clone();
                let res = WasmPluginSlot::load_bytes(
                    engine,
                    bad_bytes,
                    holder,
                    platform,
                    managed.allowed_uses.clone(),
                    managed.profile.subscribed_topics(),
                );
                match res {
                    Err(WasmError::Compile(_)) => {}
                    Ok(_) => {
                        return Err(Failure::assert(
                            "corrupt-wasm-accepted",
                            format!("{holder}: corrupt reload {kind:?} succeeded"),
                        ));
                    }
                    Err(other) => {
                        return Err(Failure::assert(
                            "corrupt-wasm-wrong-error",
                            format!(
                                "{holder}: corrupt reload {kind:?} expected Compile error, got {other}"
                            ),
                        ));
                    }
                }
                if managed.slot.is_trapped() != was_trapped {
                    return Err(Failure::assert(
                        "corrupt-reload-changed-live-slot",
                        format!("{holder}: failed reload altered live slot trapped state"),
                    ));
                }
                Ok(json!({ "op": "reload", "kind": "corrupt_rejected" }))
            }
        }
    }

    fn apply_trigger_trap(managed: &mut ManagedSlot) -> Result<Value, Failure> {
        let holder = managed.holder();
        managed.invalidate_render_cache();
        let res = managed
            .slot
            .on_surface_wit(&events::SurfaceEvent::Opened(TRAP_SURFACE.to_owned()));
        match res {
            Err(WasmError::Trapped(_)) => {}
            Ok(()) => {
                return Err(Failure::assert(
                    "trap-surface-did-not-trap",
                    format!("{holder}: opening {TRAP_SURFACE} did not trap"),
                ));
            }
            Err(other) => {
                return Err(Failure::assert(
                    "trap-surface-wrong-error",
                    format!("{holder}: expected Trapped, got {other}"),
                ));
            }
        }
        if !managed.slot.is_trapped() {
            return Err(Failure::assert(
                "trapped-flag-not-set",
                format!("{holder}: is_trapped() false after trap"),
            ));
        }
        match managed.slot.render("bar") {
            Err(WasmError::Trapped(_)) => {}
            Ok(_) => {
                return Err(Failure::assert(
                    "trapped-render-succeeded",
                    format!("{holder}: render succeeded after trap"),
                ));
            }
            Err(other) => {
                return Err(Failure::assert(
                    "trapped-render-wrong-error",
                    format!("{holder}: render after trap expected Trapped, got {other}"),
                ));
            }
        }
        Ok(json!({ "op": "trigger_trap", "trapped": true }))
    }

    fn apply(&mut self, action: WasmSlotAction) -> Result<Value, Failure> {
        self.steps = self.steps.saturating_add(1);
        let holder = action.profile.holder_id();
        let Some(managed) = self.slots.get_mut(&action.profile) else {
            return Err(Failure::assert("missing-slot", holder));
        };
        let reply = match action.op {
            SlotOp::TopicClock {
                unix,
                hour,
                minute,
                second,
                formatted,
            } => Self::apply_topic(
                managed,
                "on-topic-clock",
                "topic_clock",
                build_clock_update(unix, hour, minute, second, formatted),
            )?,
            SlotOp::TopicAudio {
                volume,
                has_level,
                muted,
                has_output,
                has_input,
                transport,
                blank_names,
            } => Self::apply_topic(
                managed,
                "on-topic-audio",
                "topic_audio",
                build_audio_update(
                    volume,
                    has_level,
                    muted,
                    has_output,
                    has_input,
                    transport,
                    blank_names,
                ),
            )?,
            SlotOp::TopicAirplayTargets { kind } => Self::apply_topic(
                managed,
                "on-topic-airplay",
                "topic_airplay_targets",
                build_airplay_update(kind),
            )?,
            SlotOp::TopicBrightness {
                level,
                has_value,
                builtin,
                display_id,
            } => Self::apply_topic(
                managed,
                "on-topic-brightness",
                "topic_brightness",
                build_brightness_update(level, has_value, builtin, display_id),
            )?,
            SlotOp::TopicBluetooth { kind } => Self::apply_topic(
                managed,
                "on-topic-bluetooth",
                "topic_bluetooth",
                build_bluetooth_update(kind),
            )?,
            SlotOp::TopicBattery { kind } => Self::apply_topic(
                managed,
                "on-topic-battery",
                "topic_battery",
                build_battery_update(kind),
            )?,
            SlotOp::TopicFocus { kind } => Self::apply_topic(
                managed,
                "on-topic-focus",
                "topic_focus",
                build_focus_update(kind),
            )?,
            SlotOp::TopicNowPlaying { kind } => Self::apply_topic(
                managed,
                "on-topic-now-playing",
                "topic_now_playing",
                build_now_playing_update(kind),
            )?,
            SlotOp::TopicWifi { kind } => Self::apply_topic(
                managed,
                "on-topic-wifi",
                "topic_wifi",
                build_wifi_update(kind),
            )?,
            SlotOp::TopicWifiScan { kind } => Self::apply_topic(
                managed,
                "on-topic-wifi-scan",
                "topic_wifi_scan",
                build_wifi_scan_update(kind),
            )?,
            SlotOp::TopicPowerAwake { mode } => Self::apply_topic(
                managed,
                "on-topic-power-awake",
                "topic_power_awake",
                build_power_awake_update(mode),
            )?,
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
                let was_trapped = managed.slot.is_trapped();
                managed.invalidate_render_cache();
                let res = managed.slot.on_media_key_wit(events::MediaKeyEvent {
                    key: key.to_wit(),
                    down,
                    modifiers,
                });
                let ran = check_guest_call(
                    holder,
                    "on-media-key",
                    was_trapped,
                    managed.slot.is_trapped(),
                    res,
                )?
                .is_some();
                json!({ "op": "media_key", "ran": ran })
            }
            SlotOp::Surface { opened, name } => {
                let ev = if opened {
                    events::SurfaceEvent::Opened(name)
                } else {
                    events::SurfaceEvent::Closed(name)
                };
                let was_trapped = managed.slot.is_trapped();
                managed.invalidate_render_cache();
                let res = managed.slot.on_surface_wit(&ev);
                let ran = check_guest_call(
                    holder,
                    "on-surface",
                    was_trapped,
                    managed.slot.is_trapped(),
                    res,
                )?
                .is_some();
                json!({ "op": "surface", "ran": ran })
            }
            SlotOp::UiPress { use_known, action } => Self::apply_ui_event(
                managed,
                "on-ui-press",
                "ui_press",
                ActionCategory::Press,
                use_known,
                action,
                ui::UiEvent::Press,
            )?,
            SlotOp::UiMiddlePress { use_known, action } => Self::apply_ui_event(
                managed,
                "on-ui-middle-press",
                "ui_middle_press",
                ActionCategory::MiddlePress,
                use_known,
                action,
                ui::UiEvent::MiddlePress,
            )?,
            SlotOp::UiScroll {
                use_known,
                action,
                dy,
            } => Self::apply_ui_event(
                managed,
                "on-ui-scroll",
                "ui_scroll",
                ActionCategory::Scroll,
                use_known,
                action,
                |id| {
                    ui::UiEvent::Scroll(ui::ScrollEvent {
                        action: id,
                        dy: dy.value(),
                    })
                },
            )?,
            SlotOp::UiToggle {
                use_known,
                action,
                checked,
            } => Self::apply_ui_event(
                managed,
                "on-ui-toggle",
                "ui_toggle",
                ActionCategory::Toggle,
                use_known,
                action,
                |id| {
                    ui::UiEvent::Toggle(ui::ToggleEvent {
                        action: id,
                        checked,
                    })
                },
            )?,
            SlotOp::UiChange {
                use_known,
                action,
                value,
                phase,
            } => Self::apply_ui_event(
                managed,
                "on-ui-change",
                "ui_change",
                ActionCategory::Change,
                use_known,
                action,
                |id| {
                    ui::UiEvent::Change(ui::ChangeEvent {
                        action: id,
                        value: value.value(),
                        phase: phase.to_wit(),
                    })
                },
            )?,
            SlotOp::UiSelect {
                use_known,
                action,
                index,
            } => Self::apply_ui_event(
                managed,
                "on-ui-select",
                "ui_select",
                ActionCategory::Select,
                use_known,
                action,
                |id| ui::UiEvent::Select(ui::SelectEvent { action: id, index }),
            )?,
            SlotOp::Timer {
                use_scheduled,
                token,
            } => {
                let was_trapped = managed.slot.is_trapped();
                if use_scheduled && managed.scheduled_tokens.is_empty() && !was_trapped {
                    managed.drain_and_verify_commands()?;
                }
                let chosen = if use_scheduled && !managed.scheduled_tokens.is_empty() {
                    let len = managed.scheduled_tokens.len();
                    let picked = managed
                        .scheduled_tokens
                        .iter()
                        .nth((token as usize) % len)
                        .copied()
                        .unwrap_or(token);
                    managed.scheduled_tokens.remove(&picked);
                    picked
                } else {
                    token
                };
                managed.invalidate_render_cache();
                let res = managed.slot.on_timer(chosen);
                let ran = check_guest_call(
                    holder,
                    "on-timer",
                    was_trapped,
                    managed.slot.is_trapped(),
                    res,
                )?
                .is_some();
                json!({ "op": "timer", "token": chosen, "ran": ran })
            }
            SlotOp::Render { surface } => Self::apply_render(&self.tokens, managed, surface)?,
            SlotOp::DrainCommands => {
                let count = managed.drain_and_verify_commands()?;
                json!({
                    "op": "drain_commands",
                    "count": count,
                    "scheduled": managed.scheduled_tokens.len(),
                })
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
            SlotOp::Reload { kind } => {
                Self::apply_reload(&self.engine, &self.probe_bytes, managed, kind)?
            }
            SlotOp::TriggerTrap => Self::apply_trigger_trap(managed)?,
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
                "Hermetic WasmPluginSlot probe component across capability profiles with all 11 WIT v2 topics, all 6 UI events, drag phases, cache coherence, reload, trap recovery, and exhaustive capability confinement"
                    .to_owned(),
            ),
            max_steps: Some(64),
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
        for profile in SlotProfile::ALL {
            for (weight, op) in op_choices() {
                out.push(Choice::exact(WasmSlotAction { profile, op }).weight(weight));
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
