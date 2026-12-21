//! Synthetic stateful native `GaryPlugin` fixture and toggleable failing `Platform` wrapper
//! for the `shell-driver` Tear model.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gary_plugin_sdk::{
    AsyncResult, CapabilityName, Effect, GaryPlugin, Input, InvariantViolation, Label, ListRow,
    MediaKey, MenuBarItem, Millis, PluginPresence, RequestId, Runtime, Surface, SurfaceEvent,
    Topics, Ui, manifest_for,
};
use gary_shell::BuiltinPlugin;
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    DiagnosticsSnapshot, DisplayId, DisplayInfo, DockEdge, PermissionsPort, Platform, PluginKind,
    PowerAction, RasterImage, Rect, SurfaceLayer, SystemSnapshot, TopicCapability, TopicPayload,
    WifiNetwork, WifiSnapshot,
};
use tear_host::Failure;

pub(super) const FIXTURE_ID: &str = "tear.fixture";
pub(super) const FIXTURE_BAR_KEY: &str = "Fixture";
pub(super) const FIXTURE_SURFACE: &str = "tear.fixture:main";
pub(super) const BAR_TARGET: &str = "builtin.bar";

pub(super) const WIFI_TOPIC: TopicCapability =
    TopicCapability::try_new(CapabilityName::WiFi).expect("wifi");
const CLOCK_TOPIC: TopicCapability =
    TopicCapability::try_new(CapabilityName::Clock).expect("clock");

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum FixtureTimer {
    Heartbeat,
    Debounce,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum PopoverPhase {
    Closed,
    Open,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum DebouncePhase {
    Idle,
    Armed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum AsyncPhase {
    Idle,
    PendingWifi { id: RequestId },
    PendingPower { id: RequestId },
    LastOk { id: RequestId, count: usize },
    LastErr { id: RequestId },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FixtureEv {
    TogglePopover,
    ScrollStep(i32),
    ArmDebounce,
    CancelDebounce,
    StartWifiScan,
    StartPowerSleep,
    ToggleWifiPower,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FixtureState {
    popover: PopoverPhase,
    debounce: DebouncePhase,
    async_phase: AsyncPhase,
    next_req_id: u64,
    scrolls: i32,
    heartbeat_fires: u32,
    debounce_fires: u32,
    wifi_power: bool,
    clock_ticks: u32,
    media_presses: u32,
}

struct FixturePlugin;

impl FixturePlugin {
    fn alloc_request_id(state: &mut FixtureState) -> RequestId {
        let id = RequestId(state.next_req_id);
        state.next_req_id = state.next_req_id.saturating_add(1);
        id
    }

    fn async_tag(phase: &AsyncPhase) -> String {
        match phase {
            AsyncPhase::Idle => "idle".to_owned(),
            AsyncPhase::PendingWifi { id } => format!("pw#{}", id.0),
            AsyncPhase::PendingPower { id } => format!("pp#{}", id.0),
            AsyncPhase::LastOk { id, count } => format!("ok#{}({count})", id.0),
            AsyncPhase::LastErr { id } => format!("err#{}", id.0),
        }
    }
}

impl GaryPlugin for FixturePlugin {
    type State = FixtureState;
    type Event = FixtureEv;
    type Timer = FixtureTimer;

    const ID: &'static str = FIXTURE_ID;
    const NAME: &'static str = "Tear Fixture";
    const CAPABILITIES: &'static [CapabilityName] = &[CapabilityName::WiFi, CapabilityName::Power];
    const SUBSCRIBES: &'static [TopicCapability] = &[WIFI_TOPIC, CLOCK_TOPIC];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;
    const MEDIA_KEYS: &'static [MediaKey] = &[MediaKey::Play];

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (
            FixtureState {
                popover: PopoverPhase::Closed,
                debounce: DebouncePhase::Idle,
                async_phase: AsyncPhase::Idle,
                next_req_id: 1,
                scrolls: 0,
                heartbeat_fires: 0,
                debounce_fires: 0,
                wifi_power: false,
                clock_ticks: 0,
                media_presses: 0,
            },
            vec![
                Effect::LogInfo("fixture:boot".to_owned()),
                Effect::TimerSet {
                    key: FixtureTimer::Heartbeat,
                    delay: Millis::from_clamped(500),
                },
            ],
        )
    }

    fn check_invariants(state: &Self::State) -> Result<(), InvariantViolation> {
        if state.next_req_id < 1 {
            return Err(InvariantViolation::new(
                "FixturePlugin",
                "next_req_id must be >= 1",
            ));
        }
        let tracked_id = match state.async_phase {
            AsyncPhase::Idle => None,
            AsyncPhase::PendingWifi { id }
            | AsyncPhase::PendingPower { id }
            | AsyncPhase::LastOk { id, .. }
            | AsyncPhase::LastErr { id } => Some(id),
        };
        if let Some(id) = tracked_id
            && (id.0 < 1 || id.0 >= state.next_req_id)
        {
            return Err(InvariantViolation::new(
                "FixturePlugin",
                format!(
                    "async RequestId {} out of bounds for next_req_id {}",
                    id.0, state.next_req_id
                ),
            ));
        }
        Ok(())
    }

    fn step(
        mut state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        let mut effects = Vec::new();
        match input {
            Input::Action(FixtureEv::TogglePopover) => {
                effects.push(Effect::SurfaceToggle(Surface::Panel));
            }
            Input::Action(FixtureEv::ScrollStep(delta)) => {
                state.scrolls = state.scrolls.saturating_add(delta);
                effects.push(Effect::LogInfo(format!("fixture:scroll:{}", state.scrolls)));
            }
            Input::Action(FixtureEv::ArmDebounce) => {
                state.debounce = DebouncePhase::Armed;
                effects.push(Effect::TimerSet {
                    key: FixtureTimer::Debounce,
                    delay: Millis::from_clamped(250),
                });
                effects.push(Effect::LogInfo("fixture:debounce-armed".to_owned()));
            }
            Input::Action(FixtureEv::CancelDebounce) => {
                state.debounce = DebouncePhase::Idle;
                effects.push(Effect::TimerCancel(FixtureTimer::Debounce));
                effects.push(Effect::LogInfo("fixture:debounce-cancelled".to_owned()));
            }
            Input::Action(FixtureEv::StartWifiScan) => {
                let id = Self::alloc_request_id(&mut state);
                state.async_phase = AsyncPhase::PendingWifi { id };
                effects.push(Effect::LogInfo(format!("fixture:async-req:wifi#{}", id.0)));
                effects.push(Effect::WifiScan(id));
            }
            Input::Action(FixtureEv::StartPowerSleep) => {
                let id = Self::alloc_request_id(&mut state);
                state.async_phase = AsyncPhase::PendingPower { id };
                effects.push(Effect::LogInfo(format!("fixture:async-req:power#{}", id.0)));
                effects.push(Effect::PowerExecute {
                    id,
                    action: PowerAction::Sleep,
                });
            }
            Input::Action(FixtureEv::ToggleWifiPower) => {
                effects.push(Effect::WifiSetPower(!state.wifi_power));
            }
            Input::Topic(TopicPayload::Wifi(snap)) => {
                state.wifi_power = snap.power.unwrap_or(false);
            }
            Input::Topic(TopicPayload::Clock(_)) => {
                state.clock_ticks = state.clock_ticks.saturating_add(1);
            }
            Input::Topic(_) => {}
            Input::MediaKey(ev) => {
                state.media_presses = state.media_presses.saturating_add(1);
                effects.push(Effect::LogInfo(format!(
                    "fixture:media:{}:{}",
                    ev.key.as_str(),
                    state.media_presses
                )));
            }
            Input::Surface(SurfaceEvent::Opened(Surface::Panel)) => {
                state.popover = PopoverPhase::Open;
                effects.push(Effect::LogInfo("fixture:surface-opened".to_owned()));
            }
            Input::Surface(SurfaceEvent::Closed(Surface::Panel)) => {
                state.popover = PopoverPhase::Closed;
                effects.push(Effect::LogInfo("fixture:surface-closed".to_owned()));
            }
            Input::Surface(_) => {}
            Input::TimerFired(FixtureTimer::Heartbeat) => {
                state.heartbeat_fires = state.heartbeat_fires.saturating_add(1);
                effects.push(Effect::TimerSet {
                    key: FixtureTimer::Heartbeat,
                    delay: Millis::from_clamped(500),
                });
                effects.push(Effect::LogInfo(format!(
                    "fixture:heartbeat:{}",
                    state.heartbeat_fires
                )));
            }
            Input::TimerFired(FixtureTimer::Debounce) => {
                state.debounce = DebouncePhase::Idle;
                state.debounce_fires = state.debounce_fires.saturating_add(1);
                effects.push(Effect::LogInfo(format!(
                    "fixture:debounce-fired:{}",
                    state.debounce_fires
                )));
            }
            Input::AsyncCompleted { id, result } => {
                let matches_pending = matches!(
                    state.async_phase,
                    AsyncPhase::PendingWifi { id: pending }
                        | AsyncPhase::PendingPower { id: pending }
                        if pending == id
                );
                if matches_pending {
                    match result {
                        Ok(res) => {
                            let count = match res {
                                AsyncResult::WifiScan(nets) => nets.len(),
                                AsyncResult::Unit => 0,
                                AsyncResult::AirplayTargets(targets) => targets.len(),
                            };
                            state.async_phase = AsyncPhase::LastOk { id, count };
                            effects.push(Effect::LogInfo(format!(
                                "fixture:async-done:ok#{}({count})",
                                id.0
                            )));
                        }
                        Err(err) => {
                            state.async_phase = AsyncPhase::LastErr { id };
                            effects.push(Effect::LogInfo(format!(
                                "fixture:async-done:err#{}:{err}",
                                id.0
                            )));
                        }
                    }
                }
            }
        }
        (state, effects)
    }

    fn render(state: &Self::State, surface: Surface, _topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                ui.menu_bar_item(
                    MenuBarItem::new(FIXTURE_BAR_KEY)
                        .active(state.popover == PopoverPhase::Open)
                        .on_press(FixtureEv::TogglePopover)
                        .on_scroll(|dy| FixtureEv::ScrollStep(if dy >= 0.0 { 1 } else { -1 })),
                    |ui| {
                        ui.label(Label::new(format!(
                            "p:{} d:{:?} s:{} h:{} f:{} c:{} w:{} m:{} a:{}",
                            u8::from(state.popover == PopoverPhase::Open),
                            state.debounce,
                            state.scrolls,
                            state.heartbeat_fires,
                            state.debounce_fires,
                            state.clock_ticks,
                            u8::from(state.wifi_power),
                            state.media_presses,
                            Self::async_tag(&state.async_phase),
                        )));
                    },
                );
            }
            Surface::Panel => {
                ui.panel(260.0, |ui| {
                    ui.list_row(ListRow::new("arm-debounce").on_press(FixtureEv::ArmDebounce));
                    ui.list_row(
                        ListRow::new("cancel-debounce").on_press(FixtureEv::CancelDebounce),
                    );
                    ui.list_row(ListRow::new("wifi-scan").on_press(FixtureEv::StartWifiScan));
                    ui.list_row(ListRow::new("power-sleep").on_press(FixtureEv::StartPowerSleep));
                    ui.list_row(ListRow::new("wifi-power").on_press(FixtureEv::ToggleWifiPower));
                });
            }
            Surface::Osd => {}
        }
    }
}

pub(super) struct ToggleFailPlatform {
    pub(super) inner: FakePlatform,
    pub(super) fail_power: Arc<AtomicBool>,
}

impl Platform for ToggleFailPlatform {
    fn permissions(&self) -> &dyn PermissionsPort {
        self.inner.permissions()
    }
    fn window_level(&self, layer: SurfaceLayer) -> isize {
        self.inner.window_level(layer)
    }
    fn snapshot_displays(&self) -> Vec<DisplayInfo> {
        self.inner.snapshot_displays()
    }
    fn read_clipboard_text(&self) -> Option<String> {
        self.inner.read_clipboard_text()
    }
    fn write_clipboard_text(&self, text: &str) -> bool {
        self.inner.write_clipboard_text(text)
    }
    fn get_brightness(&self, display: Option<&DisplayId>) -> Option<f32> {
        self.inner.get_brightness(display)
    }
    fn set_brightness(&self, display: Option<&DisplayId>, level: f32) -> bool {
        self.inner.set_brightness(display, level)
    }
    fn set_menubar_hidden(&self, hidden: bool) -> bool {
        self.inner.set_menubar_hidden(hidden)
    }
    fn get_dock_autohide(&self) -> Option<bool> {
        self.inner.get_dock_autohide()
    }
    fn set_dock_autohide(&self, enabled: bool) -> bool {
        self.inner.set_dock_autohide(enabled)
    }
    fn set_dock_reserve(&self, reserve: Option<(DockEdge, f64)>) -> bool {
        self.inner.set_dock_reserve(reserve)
    }
    fn rasterize_symbol(&self, name: &str, point_size: f64, scale: usize) -> Option<RasterImage> {
        self.inner.rasterize_symbol(name, point_size, scale)
    }
    fn system_snapshot(&self) -> SystemSnapshot {
        self.inner.system_snapshot()
    }
    fn diagnostics(&self) -> DiagnosticsSnapshot {
        self.inner.diagnostics()
    }
    fn wifi_snapshot(&self) -> WifiSnapshot {
        self.inner.wifi_snapshot()
    }
    fn wifi_set_power(&self, enabled: bool) -> Result<(), String> {
        self.inner.wifi_set_power(enabled)
    }
    fn wifi_scan(&self) -> Result<Vec<WifiNetwork>, String> {
        self.inner.wifi_scan()
    }
    fn power_action(&self, _action: PowerAction) -> Result<(), String> {
        if self.fail_power.load(Ordering::Acquire) {
            Err("injected power failure".to_owned())
        } else {
            Ok(())
        }
    }
}

pub(super) fn fixture_builtin() -> Result<BuiltinPlugin, Failure> {
    let mut manifest = manifest_for::<FixturePlugin>()
        .map_err(|e| Failure::assert("fixture-mf", e.to_string()))?;
    manifest.keep_loaded.insert(PluginKind::Panel);
    Ok(BuiltinPlugin {
        manifest,
        instantiate: || Ok(Box::new(Runtime::<FixturePlugin>::new_slot()?)),
    })
}

pub(super) fn single_display() -> Result<DisplayInfo, Failure> {
    Ok(DisplayInfo {
        id: DisplayId::parse("cg-1").map_err(|e| Failure::assert("disp", e.to_string()))?,
        index: 0,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: Some(
            gary_types::NotchRange::new(656.0, 856.0)
                .ok_or_else(|| Failure::assert("notch", "bad notch"))?,
        ),
        refresh_rate: 120,
    })
}
