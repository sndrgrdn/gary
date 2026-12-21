#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]

//! Hermetic Wasm Component probe plugin exercising every `gary:plugin@0.2.0` interface.

mod render;

use gary_plugin_sdk::{
    AirplayTarget, AwakeMode, BluetoothRadioState, DragPhase, Effect, Effects, GaryPlugin,
    InvariantViolation, Level, MediaKey, MediaKeyEvent, Millis, NonNegF64, NowPlayingCommand,
    Percent, PowerAction, Scope, SurfaceEvent, TimerToken, TopicUpdate, Topics, Ui, WifiNetwork,
    WifiRadioState, export_plugin,
};

/// Stable plugin identifier reported by [`ProbePlugin::id`].
pub const PLUGIN_ID: &str = "gary.fixture.probe";

/// Bar widget surface name.
pub const SURFACE_BAR: &str = "bar";

/// On-screen display overlay surface name.
pub const SURFACE_OSD: &str = "osd";

/// Popover panel surface name.
pub const SURFACE_MAIN: &str = "main";

/// Reserved surface name whose `Opened` event triggers a deliberate Wasm trap for host recovery tests.
pub const TRAP_SURFACE: &str = "__gary_test_trap__";

/// Default hide timeout for OSD overlays in milliseconds.
pub const OSD_HIDE_DELAY_MS: u64 = 1_500;

const OSD_HIDE_DELAY: Millis = Millis::from_clamped(OSD_HIDE_DELAY_MS);
const STEP_DELTA: f32 = 0.05;
const FINE_STEP_DELTA: f32 = 0.015;
const DEFAULT_AUDIO_DEVICE_ID: &str = "probe-out";
const DEFAULT_AIRPLAY_TARGET: &str = "Probe AirPlay";
const DEFAULT_BT_ADDRESS: &str = "aa-bb-cc-dd-ee-ff";
const DEFAULT_WIFI_SSID: &str = "ProbeNet";

/// Active metric shown in the OSD overlay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OsdKind {
    #[default]
    Volume,
    Brightness,
}

/// Explicit state machine for the OSD overlay and its hide timer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OsdState {
    #[default]
    Hidden,
    Visible {
        kind: OsdKind,
        level: Percent,
        muted: bool,
        hide_timer: Option<TimerToken>,
    },
}

/// Explicit drag lifecycle for continuous sliders.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SliderDrag {
    #[default]
    Idle,
    Dragging(Percent),
    Committed(Percent),
}

/// Pure deterministic state for [`ProbePlugin`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeState {
    pub main_open: bool,
    pub osd: OsdState,
    pub volume: Percent,
    pub muted: bool,
    pub brightness: Percent,
    pub volume_drag: SliderDrag,
    pub brightness_drag: SliderDrag,
    pub radio_enabled: bool,
    pub awake_mode: AwakeMode,
    pub airplay_targets: Vec<AirplayTarget>,
    pub wifi_networks: Vec<WifiNetwork>,
    pub last_error: Option<String>,
    pub error_count: u64,
    pub topics_seen: u64,
    pub media_keys_seen: u64,
    pub timers_fired: u64,
    pub actions_seen: u64,
}

impl Default for ProbeState {
    fn default() -> Self {
        Self {
            main_open: false,
            osd: OsdState::Hidden,
            volume: Percent::clamped(0.5),
            muted: false,
            brightness: Percent::clamped(0.75),
            volume_drag: SliderDrag::Idle,
            brightness_drag: SliderDrag::Idle,
            radio_enabled: true,
            awake_mode: AwakeMode::Off,
            airplay_targets: Vec::new(),
            wifi_networks: Vec::new(),
            last_error: None,
            error_count: 0,
            topics_seen: 0,
            media_keys_seen: 0,
            timers_fired: 0,
            actions_seen: 0,
        }
    }
}

/// Interactive UI action events emitted by [`ProbePlugin`] surfaces.
#[derive(Clone, Debug, PartialEq)]
pub enum ProbeEvent {
    BarPress,
    BarMiddlePress,
    BarScroll(f32),
    DragVolume(Percent, DragPhase),
    DragBrightness(Percent, DragPhase),
    ToggleRadio(bool),
    SelectAwake(u32),
    PlayToggle,
    NextTrack,
    PrevTrack,
    AudioDeviceAndAirplay,
    AudioToggleMute,
    BluetoothConnect,
    BluetoothDisconnect,
    WifiScanAndJoin,
    WifiForget,
    PowerExecute,
    SurfaceAndTimer,
    HideSurfaces,
    RefreshAll,
}

/// Standalone Wasm Component test fixture plugin.
pub struct ProbePlugin;

#[expect(
    clippy::panic,
    reason = "deliberate trap entrypoint for host VmFailed and RestartBudget tests"
)]
fn trigger_test_trap() -> ! {
    panic!("gary probe deliberate test trap");
}

pub(crate) const fn awake_mode_to_index(mode: AwakeMode) -> u32 {
    match mode {
        AwakeMode::Off => 0,
        AwakeMode::System => 1,
        AwakeMode::Display => 2,
    }
}

const fn awake_mode_from_index(index: u32) -> AwakeMode {
    match index {
        1 => AwakeMode::System,
        2 => AwakeMode::Display,
        _ => AwakeMode::Off,
    }
}

fn check_percent(name: &str, value: Percent) -> Result<(), InvariantViolation> {
    let raw = value.value();
    if !raw.is_finite() || !(0.0..=1.0).contains(&raw) {
        return Err(InvariantViolation(format!("{name} out of range: {raw}")));
    }
    Ok(())
}

fn check_drag(name: &str, drag: SliderDrag) -> Result<(), InvariantViolation> {
    match drag {
        SliderDrag::Idle => Ok(()),
        SliderDrag::Dragging(v) | SliderDrag::Committed(v) => check_percent(name, v),
    }
}

fn show_osd(
    state: &mut ProbeState,
    kind: OsdKind,
    level: Percent,
    muted: bool,
    mut effects: Effects,
) -> Effects {
    if let OsdState::Visible {
        hide_timer: Some(prev),
        ..
    } = state.osd
    {
        effects = effects.timer_cancel(prev);
    }
    state.osd = OsdState::Visible {
        kind,
        level,
        muted,
        hide_timer: None,
    };
    effects
        .surface_summon(SURFACE_OSD)
        .timer_after(OSD_HIDE_DELAY)
}

pub(crate) fn effective_volume(state: &ProbeState, topics: &Topics) -> (Percent, bool) {
    match state.volume_drag {
        SliderDrag::Dragging(v) | SliderDrag::Committed(v) => (v, false),
        SliderDrag::Idle => match topics.audio_output().map(|d| d.level) {
            Some(Level::Active(v)) => (v, false),
            Some(Level::Muted(v)) => (v, true),
            Some(Level::Unavailable) | None => (state.volume, state.muted),
        },
    }
}

pub(crate) fn effective_brightness(state: &ProbeState, topics: &Topics) -> Percent {
    match state.brightness_drag {
        SliderDrag::Dragging(v) | SliderDrag::Committed(v) => v,
        SliderDrag::Idle => topics
            .primary_display()
            .and_then(|d| d.brightness)
            .unwrap_or(state.brightness),
    }
}

impl GaryPlugin for ProbePlugin {
    type State = ProbeState;
    type Event = ProbeEvent;

    fn id() -> &'static str {
        PLUGIN_ID
    }

    fn check_invariants(state: &ProbeState) -> Result<(), InvariantViolation> {
        check_percent("volume", state.volume)?;
        check_percent("brightness", state.brightness)?;
        check_drag("volume_drag", state.volume_drag)?;
        check_drag("brightness_drag", state.brightness_drag)?;
        if let OsdState::Visible { level, .. } = state.osd {
            check_percent("osd.level", level)?;
        }
        if awake_mode_to_index(state.awake_mode) >= 3 {
            return Err(InvariantViolation("awake_mode index out of bounds".into()));
        }
        if state.last_error.is_some() && state.error_count == 0 {
            return Err(InvariantViolation(
                "last_error present while error_count is 0".into(),
            ));
        }
        if state.last_error.is_none() && state.error_count > 0 {
            return Err(InvariantViolation(
                "error_count > 0 while last_error is None".into(),
            ));
        }
        Ok(())
    }

    fn render(state: &ProbeState, surface: &str, topics: &Topics, ui: &mut Ui<ProbeEvent>) {
        match surface {
            SURFACE_BAR => render::render_bar(state, topics, ui),
            SURFACE_OSD => render::render_osd(state, topics, ui),
            SURFACE_MAIN => render::render_main(state, topics, ui),
            _ => {}
        }
    }

    fn on_action(
        mut state: ProbeState,
        event: ProbeEvent,
        topics: &Topics,
    ) -> (ProbeState, Effects) {
        state.actions_seen = state.actions_seen.saturating_add(1);
        match event {
            ProbeEvent::BarPress => (state, Effects::none().surface_toggle(SURFACE_MAIN)),
            ProbeEvent::BarMiddlePress => {
                let (_, currently_muted) = effective_volume(&state, topics);
                let next_muted = !currently_muted;
                state.muted = next_muted;
                (
                    state,
                    Effects::none().audio_set_muted(next_muted, Scope::Output),
                )
            }
            ProbeEvent::BarScroll(dy) => {
                if !dy.is_finite() || dy == 0.0 {
                    return (state, Effects::none());
                }
                let (current, _) = effective_volume(&state, topics);
                let delta = if dy > 0.0 { STEP_DELTA } else { -STEP_DELTA };
                let next = current.step(delta);
                state.volume = next;
                state.muted = false;
                let effects = show_osd(
                    &mut state,
                    OsdKind::Volume,
                    next,
                    false,
                    Effects::none().audio_set_volume(next, Scope::Output),
                );
                (state, effects)
            }
            ProbeEvent::DragVolume(value, phase) => match phase {
                DragPhase::Start | DragPhase::Move => {
                    let was_muted = state.muted;
                    state.volume_drag = SliderDrag::Dragging(value);
                    state.volume = value;
                    let unmute = was_muted && value.value() > 0.01;
                    if unmute {
                        state.muted = false;
                    }
                    let effects = Effects::none()
                        .audio_set_volume(value, Scope::Output)
                        .push_if(
                            unmute,
                            Effect::AudioSetMuted {
                                muted: false,
                                scope: Scope::Output,
                            },
                        );
                    (state, effects)
                }
                DragPhase::Commit => {
                    state.volume_drag = SliderDrag::Committed(value);
                    state.volume = value;
                    (
                        state,
                        Effects::none().audio_set_volume(value, Scope::Output),
                    )
                }
                DragPhase::Cancel => {
                    state.volume_drag = SliderDrag::Idle;
                    (state, Effects::none())
                }
            },
            ProbeEvent::DragBrightness(value, phase) => {
                let display = topics.primary_display().map(|d| d.id.clone());
                match phase {
                    DragPhase::Start | DragPhase::Move => {
                        state.brightness_drag = SliderDrag::Dragging(value);
                        state.brightness = value;
                        (state, Effects::none().brightness_set(value, display))
                    }
                    DragPhase::Commit => {
                        state.brightness_drag = SliderDrag::Committed(value);
                        state.brightness = value;
                        (state, Effects::none().brightness_set(value, display))
                    }
                    DragPhase::Cancel => {
                        state.brightness_drag = SliderDrag::Idle;
                        (state, Effects::none())
                    }
                }
            }
            ProbeEvent::ToggleRadio(checked) => {
                state.radio_enabled = checked;
                (
                    state,
                    Effects::none()
                        .bluetooth_set_power(checked)
                        .bluetooth_discover(checked)
                        .wifi_set_power(checked),
                )
            }
            ProbeEvent::SelectAwake(index) => {
                let mode = awake_mode_from_index(index);
                state.awake_mode = mode;
                (state, Effects::none().power_set_awake(mode))
            }
            ProbeEvent::PlayToggle => (
                state,
                Effects::none()
                    .now_playing_control(NowPlayingCommand::Toggle)
                    .now_playing_seek(NonNegF64::clamped(30.0)),
            ),
            ProbeEvent::NextTrack => (
                state,
                Effects::none().now_playing_control(NowPlayingCommand::Next),
            ),
            ProbeEvent::PrevTrack => (
                state,
                Effects::none().now_playing_control(NowPlayingCommand::Previous),
            ),
            ProbeEvent::AudioDeviceAndAirplay => {
                let device_id = topics
                    .audio_devices()
                    .first()
                    .map_or(DEFAULT_AUDIO_DEVICE_ID, |d| d.id.as_str())
                    .to_owned();
                let target = state
                    .airplay_targets
                    .first()
                    .map_or(DEFAULT_AIRPLAY_TARGET, |t| t.name.as_str())
                    .to_owned();
                (
                    state,
                    Effects::none()
                        .audio_set_default_device(device_id, Scope::Output)
                        .audio_load_airplay()
                        .audio_select_airplay(target)
                        .log_info("probe: audio"),
                )
            }
            ProbeEvent::AudioToggleMute => {
                let next_muted = !state.muted;
                state.muted = next_muted;
                (
                    state,
                    Effects::none()
                        .audio_set_muted(next_muted, Scope::Output)
                        .audio_set_muted(next_muted, Scope::Input),
                )
            }
            ProbeEvent::BluetoothConnect => (
                state,
                Effects::none()
                    .bluetooth_connect(DEFAULT_BT_ADDRESS)
                    .bluetooth_pair(DEFAULT_BT_ADDRESS)
                    .bluetooth_request_access()
                    .log_info("probe: bluetooth"),
            ),
            ProbeEvent::BluetoothDisconnect => (
                state,
                Effects::none()
                    .bluetooth_disconnect(DEFAULT_BT_ADDRESS)
                    .bluetooth_discover(false),
            ),
            ProbeEvent::WifiScanAndJoin => (
                state,
                Effects::none()
                    .wifi_scan()
                    .wifi_join(DEFAULT_WIFI_SSID, Some("probe-pass".to_owned()))
                    .wifi_request_location()
                    .log_warn("probe: wifi"),
            ),
            ProbeEvent::WifiForget => (state, Effects::none().wifi_forget(DEFAULT_WIFI_SSID)),
            ProbeEvent::PowerExecute => (
                state,
                Effects::none()
                    .power_execute(PowerAction::Sleep)
                    .log_warn("probe: power"),
            ),
            ProbeEvent::SurfaceAndTimer => {
                let (vol, muted) = effective_volume(&state, topics);
                let effects = show_osd(
                    &mut state,
                    OsdKind::Volume,
                    vol,
                    muted,
                    Effects::none().log_error("probe: surface-timer"),
                );
                (state, effects)
            }
            ProbeEvent::HideSurfaces => {
                let mut effects = Effects::none();
                if let OsdState::Visible {
                    hide_timer: Some(tok),
                    ..
                } = state.osd
                {
                    effects = effects.timer_cancel(tok);
                }
                state.osd = OsdState::Hidden;
                state.main_open = false;
                (
                    state,
                    effects.surface_hide(SURFACE_OSD).surface_hide(SURFACE_MAIN),
                )
            }
            ProbeEvent::RefreshAll => (
                state,
                Effects::none()
                    .audio_load_airplay()
                    .wifi_scan()
                    .bluetooth_discover(true)
                    .log_info("probe: refresh"),
            ),
        }
    }

    fn on_topic(
        mut state: ProbeState,
        update: TopicUpdate,
        _topics: &Topics,
    ) -> (ProbeState, Effects) {
        state.topics_seen = state.topics_seen.saturating_add(1);
        match update {
            TopicUpdate::Audio(snapshot) => {
                if matches!(state.volume_drag, SliderDrag::Committed(_)) {
                    state.volume_drag = SliderDrag::Idle;
                }
                if let Some(out) = snapshot.output {
                    match out.level {
                        Level::Active(v) => {
                            state.volume = v;
                            state.muted = false;
                        }
                        Level::Muted(v) => {
                            state.volume = v;
                            state.muted = true;
                        }
                        Level::Unavailable => {}
                    }
                }
            }
            TopicUpdate::Brightness(snapshot) => {
                if matches!(state.brightness_drag, SliderDrag::Committed(_)) {
                    state.brightness_drag = SliderDrag::Idle;
                }
                if let Some(level) = snapshot
                    .displays
                    .iter()
                    .find(|d| d.builtin && d.brightness.is_some())
                    .or_else(|| snapshot.displays.iter().find(|d| d.brightness.is_some()))
                    .and_then(|d| d.brightness)
                {
                    state.brightness = level;
                }
            }
            TopicUpdate::Bluetooth(snapshot) => {
                state.radio_enabled = matches!(snapshot.radio, BluetoothRadioState::On(_));
            }
            TopicUpdate::Wifi(snapshot) => {
                state.radio_enabled = matches!(
                    snapshot.radio,
                    WifiRadioState::Disconnected | WifiRadioState::Connected(_)
                );
            }
            TopicUpdate::PowerAwake(mode) => {
                state.awake_mode = mode;
            }
            TopicUpdate::Clock(_)
            | TopicUpdate::Battery(_)
            | TopicUpdate::Focus(_)
            | TopicUpdate::NowPlaying(_)
            | TopicUpdate::AirplayTargets(_)
            | TopicUpdate::WifiScan(_) => {}
        }
        (state, Effects::none())
    }

    fn on_media_key(
        mut state: ProbeState,
        ev: MediaKeyEvent,
        topics: &Topics,
    ) -> (ProbeState, Effects) {
        if !ev.down {
            return (state, Effects::none());
        }
        state.media_keys_seen = state.media_keys_seen.saturating_add(1);
        let step = if ev.modifiers.shift && ev.modifiers.option {
            FINE_STEP_DELTA
        } else {
            STEP_DELTA
        };
        match ev.key {
            MediaKey::VolumeUp | MediaKey::VolumeDown => {
                let (cur, _) = effective_volume(&state, topics);
                let delta = if ev.key == MediaKey::VolumeUp {
                    step
                } else {
                    -step
                };
                let next = cur.step(delta);
                state.volume = next;
                state.muted = false;
                let effects = show_osd(
                    &mut state,
                    OsdKind::Volume,
                    next,
                    false,
                    Effects::none().audio_set_volume(next, Scope::Output),
                );
                (state, effects)
            }
            MediaKey::Mute => {
                let (cur, currently_muted) = effective_volume(&state, topics);
                let next_muted = !currently_muted;
                state.muted = next_muted;
                let effects = show_osd(
                    &mut state,
                    OsdKind::Volume,
                    cur,
                    next_muted,
                    Effects::none().audio_set_muted(next_muted, Scope::Output),
                );
                (state, effects)
            }
            MediaKey::BrightnessUp | MediaKey::BrightnessDown => {
                let cur = effective_brightness(&state, topics);
                let delta = if ev.key == MediaKey::BrightnessUp {
                    step
                } else {
                    -step
                };
                let next = cur.step(delta);
                state.brightness = next;
                let display = topics.primary_display().map(|d| d.id.clone());
                let effects = show_osd(
                    &mut state,
                    OsdKind::Brightness,
                    next,
                    false,
                    Effects::none().brightness_set(next, display),
                );
                (state, effects)
            }
        }
    }

    fn on_surface(
        mut state: ProbeState,
        ev: SurfaceEvent,
        _topics: &Topics,
    ) -> (ProbeState, Effects) {
        match ev {
            SurfaceEvent::Opened(name) => {
                if name == TRAP_SURFACE {
                    trigger_test_trap();
                }
                match name.as_str() {
                    SURFACE_MAIN => {
                        state.main_open = true;
                        (state, Effects::none().audio_load_airplay().wifi_scan())
                    }
                    SURFACE_OSD => {
                        if matches!(state.osd, OsdState::Hidden) {
                            state.osd = OsdState::Visible {
                                kind: OsdKind::Volume,
                                level: state.volume,
                                muted: state.muted,
                                hide_timer: None,
                            };
                        }
                        (state, Effects::none())
                    }
                    _ => (state, Effects::none()),
                }
            }
            SurfaceEvent::Closed(name) => match name.as_str() {
                SURFACE_MAIN => {
                    state.main_open = false;
                    (state, Effects::none())
                }
                SURFACE_OSD => {
                    let mut effects = Effects::none();
                    if let OsdState::Visible {
                        hide_timer: Some(tok),
                        ..
                    } = state.osd
                    {
                        effects = effects.timer_cancel(tok);
                    }
                    state.osd = OsdState::Hidden;
                    (state, effects)
                }
                _ => (state, Effects::none()),
            },
        }
    }

    fn on_timer_scheduled(mut state: ProbeState, token: TimerToken) -> (ProbeState, Effects) {
        match &mut state.osd {
            OsdState::Visible { hide_timer, .. } => {
                let superseded = hide_timer.replace(token);
                let effects = match superseded {
                    Some(prev) => Effects::none().timer_cancel(prev),
                    None => Effects::none(),
                };
                (state, effects)
            }
            OsdState::Hidden => (state, Effects::none().timer_cancel(token)),
        }
    }

    fn on_timer_fired(mut state: ProbeState, token: TimerToken) -> (ProbeState, Effects) {
        if let OsdState::Visible {
            hide_timer: Some(active),
            ..
        } = state.osd
            && active == token
        {
            state.osd = OsdState::Hidden;
            state.timers_fired = state.timers_fired.saturating_add(1);
            return (state, Effects::none().surface_hide(SURFACE_OSD));
        }
        (state, Effects::none())
    }

    fn on_airplay_loaded(
        mut state: ProbeState,
        targets: Vec<AirplayTarget>,
    ) -> (ProbeState, Effects) {
        state.airplay_targets = targets;
        (state, Effects::none())
    }

    fn on_wifi_scanned(mut state: ProbeState, networks: Vec<WifiNetwork>) -> (ProbeState, Effects) {
        state.wifi_networks = networks;
        (state, Effects::none())
    }

    fn on_effect_failed(mut state: ProbeState, message: String) -> (ProbeState, Effects) {
        state.last_error = Some(message);
        state.error_count = state.error_count.saturating_add(1);
        (state, Effects::none())
    }
}

export_plugin!(ProbePlugin);

#[cfg(test)]
mod tests {
    use super::*;
    use gary_plugin_sdk::testing::{FuzzConfig, Harness, fuzz_plugin};
    use gary_plugin_sdk::{
        AudioSnapshot, BatteryCell, BatterySnapshot, BluetoothDevice, BluetoothPermission,
        BluetoothPowered, BluetoothSnapshot, BrightnessSnapshot, ClockSnapshot, DeviceKind,
        DeviceState, DeviceSummary, DisplayLevel, FocusMode, FocusSnapshot, Input,
        LocationPermission, Modifiers, NowPlayingTrack, PowerSource, Transport, UiEvent, UiNode,
        WifiConnection, WifiSnapshot,
    };

    #[test]
    fn renders_all_three_surfaces_and_returns_none_for_unknown() {
        let mut h = Harness::<ProbePlugin>::new()
            .with_clock(ClockSnapshot {
                unix: 1_700_000_000,
                hour: 9,
                minute: 41,
                second: 0,
                text: "09:41".to_owned(),
                formatted: "09:41".to_owned(),
            })
            .with_battery(BatterySnapshot::Present(BatteryCell {
                percent: Percent::clamped(0.82),
                source: PowerSource::Battery,
                charging: false,
            }))
            .with_focus(FocusSnapshot::Available(FocusMode::Active(
                "Work".to_owned(),
            )))
            .with_now_playing(Some(NowPlayingTrack {
                title: "Probe Song".to_owned(),
                artist: Some("Gary".to_owned()),
                album: None,
                playing: true,
                elapsed_secs: Some(NonNegF64::clamped(10.0)),
                duration_secs: Some(NonNegF64::clamped(180.0)),
                has_artwork: true,
            }));

        let bar = h.render(SURFACE_BAR).expect("bar tree");
        assert!(bar.nodes.iter().any(|n| matches!(
            n,
            UiNode::BarPill(p)
                if p.on_press.is_some() && p.on_middle_press.is_some() && p.on_scroll.is_some()
        )));
        assert!(
            bar.nodes
                .iter()
                .any(|n| matches!(n, UiNode::Label(l) if l.text == "09:41"))
        );

        let osd = h.render(SURFACE_OSD).expect("osd tree");
        assert!(osd.nodes.iter().any(|n| matches!(n, UiNode::OsdPill(_))));
        assert!(
            osd.nodes
                .iter()
                .any(|n| matches!(n, UiNode::ProgressTrack(_)))
        );

        let main = h.render(SURFACE_MAIN).expect("main tree");
        assert!(main.nodes.iter().any(|n| matches!(n, UiNode::Popover(_))));
        assert!(
            main.nodes
                .iter()
                .any(|n| matches!(n, UiNode::PanelHeader(_)))
        );
        assert!(
            main.nodes
                .iter()
                .any(|n| matches!(n, UiNode::SectionLabel(_)))
        );
        assert!(main.nodes.iter().any(|n| matches!(n, UiNode::Hairline)));
        assert!(main.nodes.iter().any(|n| matches!(n, UiNode::Slider(_))));
        assert!(
            main.nodes
                .iter()
                .any(|n| matches!(n, UiNode::ToggleSwitch(_)))
        );
        assert!(
            main.nodes
                .iter()
                .any(|n| matches!(n, UiNode::Segmented(s) if s.options.len() == 3))
        );
        assert!(main.nodes.iter().any(|n| matches!(n, UiNode::ListRow(_))));
        assert!(
            main.nodes
                .iter()
                .any(|n| matches!(n, UiNode::IconButton(_)))
        );
        assert!(
            main.nodes
                .iter()
                .any(|n| matches!(n, UiNode::EmptyState(e) if e.action.is_some()))
        );
        assert!(
            main.nodes
                .iter()
                .any(|n| matches!(n, UiNode::NowPlayingArtwork(_)))
        );
        assert!(
            main.nodes
                .iter()
                .any(|n| matches!(n, UiNode::Col(c) if c.max_height.is_some()))
        );

        assert_eq!(h.render("unknown"), None);
        h.check_invariants().expect("invariants hold");
    }

    #[test]
    fn exercises_all_host_capabilities_and_topics() {
        let mut h = Harness::<ProbePlugin>::new()
            .with_audio(AudioSnapshot {
                devices: vec![DeviceSummary {
                    id: "spk-1".to_owned(),
                    name: "Speakers".to_owned(),
                    transport: Transport::BuiltIn,
                    kind: DeviceKind::Speaker,
                    output: true,
                    input: false,
                }],
                output: Some(DeviceState {
                    id: "spk-1".to_owned(),
                    name: "Speakers".to_owned(),
                    transport: Transport::BuiltIn,
                    kind: DeviceKind::Speaker,
                    level: Level::Active(Percent::clamped(0.5)),
                }),
                input: None,
            })
            .with_brightness(BrightnessSnapshot {
                displays: vec![DisplayLevel {
                    id: "disp-0".to_owned(),
                    builtin: true,
                    brightness: Some(Percent::clamped(0.6)),
                    control: Some("builtin".to_owned()),
                }],
            })
            .with_airplay(vec![AirplayTarget {
                name: "Living Room".to_owned(),
                selected: false,
            }])
            .with_wifi_networks(vec![WifiNetwork {
                ssid: "ProbeNet".to_owned(),
                bssid: None,
                rssi_dbm: -45,
                noise_dbm: -90,
                channel: Some(36),
                secure: true,
                known: true,
            }]);

        h.press_bar_pill(SURFACE_BAR);
        h.observe(&[Effect::SurfaceToggle(SURFACE_MAIN.to_owned())]);

        h.middle_press_bar_pill(SURFACE_BAR);
        h.observe(&[Effect::AudioSetMuted {
            muted: true,
            scope: Scope::Output,
        }]);

        h.scroll_bar_pill(SURFACE_BAR, f32::NAN);
        h.observe(&[]);

        h.scroll_bar_pill(SURFACE_BAR, 1.0);
        assert!(matches!(h.state().osd, OsdState::Visible { .. }));
        h.clear_effects();

        h.drag(
            SURFACE_MAIN,
            "Output Volume",
            Percent::clamped(0.8),
            DragPhase::Move,
        );
        h.observe(&[Effect::AudioSetVolume {
            volume: Percent::clamped(0.8),
            scope: Scope::Output,
        }]);

        h.drag(
            SURFACE_MAIN,
            "Output Volume",
            Percent::clamped(0.2),
            DragPhase::Cancel,
        );
        h.observe(&[]);
        assert_eq!(h.state().volume_drag, SliderDrag::Idle);

        h.slide(SURFACE_MAIN, "Display Brightness", Percent::clamped(0.4));
        h.observe(&[Effect::BrightnessSet {
            level: Percent::clamped(0.4),
            display: Some("disp-0".to_owned()),
        }]);

        let main_tree = h.render(SURFACE_MAIN).expect("main tree");
        let switch_id = main_tree
            .nodes
            .iter()
            .find_map(|n| match n {
                UiNode::ToggleSwitch(s) => s.on_toggle,
                _ => None,
            })
            .expect("toggle switch action");
        h.dispatch_ui(UiEvent::Toggle {
            action: switch_id,
            checked: false,
        });
        h.observe(&[
            Effect::BluetoothSetPower(false),
            Effect::BluetoothDiscover(false),
            Effect::WifiSetPower(false),
        ]);

        h.select_segmented(SURFACE_MAIN, 2);
        h.observe(&[Effect::PowerSetAwake(AwakeMode::Display)]);

        h.click_icon_button(SURFACE_MAIN, "Play Toggle");
        h.observe(&[
            Effect::NowPlayingControl(NowPlayingCommand::Toggle),
            Effect::NowPlayingSeek(NonNegF64::clamped(30.0)),
        ]);

        h.click_icon_button(SURFACE_MAIN, "Next Track");
        h.observe(&[Effect::NowPlayingControl(NowPlayingCommand::Next)]);

        h.click_icon_button(SURFACE_MAIN, "Previous Track");
        h.observe(&[Effect::NowPlayingControl(NowPlayingCommand::Previous)]);

        h.click_row(SURFACE_MAIN, "Audio Output");
        h.observe(&[
            Effect::AudioSetDefaultDevice {
                id: "spk-1".to_owned(),
                scope: Scope::Output,
            },
            Effect::AudioLoadAirplay,
            Effect::AudioSelectAirplay(DEFAULT_AIRPLAY_TARGET.to_owned()),
            Effect::LogInfo("probe: audio".to_owned()),
        ]);
        assert_eq!(h.state().airplay_targets.len(), 1);

        h.click_row(SURFACE_MAIN, "Audio Mute");
        h.observe(&[
            Effect::AudioSetMuted {
                muted: true,
                scope: Scope::Output,
            },
            Effect::AudioSetMuted {
                muted: true,
                scope: Scope::Input,
            },
        ]);

        h.click_row(SURFACE_MAIN, "Bluetooth Connect");
        h.observe(&[
            Effect::BluetoothConnect(DEFAULT_BT_ADDRESS.to_owned()),
            Effect::BluetoothPair(DEFAULT_BT_ADDRESS.to_owned()),
            Effect::BluetoothRequestAccess,
            Effect::LogInfo("probe: bluetooth".to_owned()),
        ]);

        h.click_row(SURFACE_MAIN, "Bluetooth Disconnect");
        h.observe(&[
            Effect::BluetoothDisconnect(DEFAULT_BT_ADDRESS.to_owned()),
            Effect::BluetoothDiscover(false),
        ]);

        h.click_row(SURFACE_MAIN, "Wi-Fi Scan & Join");
        h.observe(&[
            Effect::WifiScan,
            Effect::WifiJoin {
                ssid: DEFAULT_WIFI_SSID.to_owned(),
                password: Some("probe-pass".to_owned()),
            },
            Effect::WifiRequestLocation,
            Effect::LogWarn("probe: wifi".to_owned()),
        ]);
        assert_eq!(h.state().wifi_networks.len(), 1);

        h.click_row(SURFACE_MAIN, "Wi-Fi Forget");
        h.observe(&[Effect::WifiForget(DEFAULT_WIFI_SSID.to_owned())]);

        h.click_row(SURFACE_MAIN, "Power Action");
        h.observe(&[
            Effect::PowerExecute(PowerAction::Sleep),
            Effect::LogWarn("probe: power".to_owned()),
        ]);

        h.click_row(SURFACE_MAIN, "Surface & Timer");
        assert!(matches!(
            h.state().osd,
            OsdState::Visible {
                hide_timer: Some(_),
                ..
            }
        ));
        h.clear_effects();

        let empty_action = main_tree
            .nodes
            .iter()
            .find_map(|n| match n {
                UiNode::EmptyState(e) => e.action.as_ref().map(|a| a.on_action),
                _ => None,
            })
            .expect("empty state action");
        h.dispatch_ui(UiEvent::Press(empty_action));
        h.observe(&[
            Effect::AudioLoadAirplay,
            Effect::WifiScan,
            Effect::BluetoothDiscover(true),
            Effect::LogInfo("probe: refresh".to_owned()),
        ]);

        h.click_row(SURFACE_MAIN, "Hide Surfaces");
        assert_eq!(h.state().osd, OsdState::Hidden);
        h.clear_effects();

        h.send(Input::Topic(TopicUpdate::Bluetooth(BluetoothSnapshot {
            radio: BluetoothRadioState::On(BluetoothPowered {
                devices: vec![BluetoothDevice {
                    address: DEFAULT_BT_ADDRESS.to_owned(),
                    name: Some("Headphones".to_owned()),
                    connected: true,
                    battery: Some(90),
                }],
                nearby: Vec::new(),
            }),
            permission: BluetoothPermission::Allowed,
        })));
        h.send(Input::Topic(TopicUpdate::Wifi(WifiSnapshot {
            radio: WifiRadioState::Connected(WifiConnection {
                ssid: Some(DEFAULT_WIFI_SSID.to_owned()),
                rssi_dbm: Some(-50),
                transmit_rate_mbps: Some(NonNegF64::clamped(866.0)),
            }),
            location: LocationPermission::Allowed,
            interface_name: Some("en0".to_owned()),
        })));
        h.send(Input::Topic(TopicUpdate::PowerAwake(AwakeMode::System)));
        assert_eq!(h.state().awake_mode, AwakeMode::System);

        h.fail_next_effect("capability denied");
        h.click_row(SURFACE_MAIN, "Power Action");
        assert_eq!(h.state().last_error.as_deref(), Some("capability denied"));
        assert_eq!(h.state().error_count, 1);

        h.check_invariants().expect("invariants hold");
    }

    #[test]
    fn media_keys_drive_osd_and_timer_lifecycle() {
        let mut h = Harness::<ProbePlugin>::new();
        h.send(Input::MediaKey(MediaKeyEvent {
            key: MediaKey::VolumeUp,
            down: true,
            modifiers: Modifiers::default(),
        }));
        let token = match h.state().osd {
            OsdState::Visible {
                hide_timer: Some(tok),
                ..
            } => tok,
            other => panic!("expected visible osd with hide timer, got {other:?}"),
        };
        h.clear_effects();

        h.send(Input::TimerFired(token));
        h.observe(&[Effect::SurfaceHide(SURFACE_OSD.to_owned())]);
        assert_eq!(h.state().osd, OsdState::Hidden);
        assert_eq!(h.state().timers_fired, 1);

        h.send(Input::MediaKey(MediaKeyEvent {
            key: MediaKey::BrightnessDown,
            down: true,
            modifiers: Modifiers {
                shift: true,
                option: true,
                ..Modifiers::default()
            },
        }));
        let second_token = match h.state().osd {
            OsdState::Visible {
                hide_timer: Some(tok),
                ..
            } => tok,
            other => panic!("expected visible osd with hide timer, got {other:?}"),
        };
        h.clear_effects();

        h.send(Input::Surface(SurfaceEvent::Closed(SURFACE_OSD.to_owned())));
        h.observe(&[Effect::TimerCancel(second_token)]);
        assert_eq!(h.state().osd, OsdState::Hidden);
        h.check_invariants().expect("invariants hold");
    }

    #[test]
    #[should_panic(expected = "gary probe deliberate test trap")]
    fn reserved_trap_surface_triggers_deliberate_trap() {
        let mut h = Harness::<ProbePlugin>::new();
        h.send(Input::Surface(SurfaceEvent::Opened(
            TRAP_SURFACE.to_owned(),
        )));
    }

    #[test]
    fn passes_500_run_sdk_invariant_fuzz() {
        let report = fuzz_plugin::<ProbePlugin>(FuzzConfig {
            seed: 0x5EED_CAFE,
            runs: 500,
            max_steps: 32,
            surfaces: &[SURFACE_BAR, SURFACE_MAIN, SURFACE_OSD],
        })
        .expect("ProbePlugin must pass 500-run invariant fuzz");
        assert_eq!(report.runs, 500);
    }
}
