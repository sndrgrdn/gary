#[allow(unsafe_code)]
#[allow(clippy::unwrap_used)]
#[allow(clippy::expect_used)]
#[allow(clippy::panic)]
mod bindings {
    pub use wit_bindgen;

    wit_bindgen::generate!({
        path: "../../wit",
        world: "plugin",
        pub_export_macro: true,
        default_bindings_module: "gary_plugin_sdk::__wasm_bridge",
        runtime_path: "gary_plugin_sdk::__wasm_bridge::wit_bindgen::rt",
        bitflags_path: "gary_plugin_sdk::__wasm_bridge::wit_bindgen::rt::bitflags",
    });
}

pub use bindings::*;

use crate::domain::{
    AirplayTarget, Align, AudioSnapshot, AwakeMode, BatteryCell, BatterySnapshot, BluetoothDevice,
    BluetoothNearby, BluetoothSnapshot, BrightnessSnapshot, ClockSnapshot, DeviceKind, DeviceState,
    DeviceSummary, DisplayLevel, FocusMode, FocusSnapshot, Icon, Justify, Level,
    LocationPermission, MediaKey, MediaKeyEvent, Modifiers, NowPlayingCommand, NowPlayingSnapshot,
    NowPlayingTrack, Percent, PowerAction, PowerSource, Scope, SurfaceEvent, Tone, TopicUpdate,
    Transport, Weight, WifiConnection, WifiNetwork, WifiRadioState, WifiSnapshot,
};
use crate::effects::Effect;
use crate::plugin::{EffectRunner, GaryPlugin, Input, Runtime};
use crate::ui::{DragPhase, UiEvent, UiNode, UiTree};

struct WasmEffectRunner;

fn unit_effect<E>(res: Result<(), String>) -> Option<Input<E>> {
    res.err().map(Input::EffectFailed)
}

impl EffectRunner for WasmEffectRunner {
    fn run<E>(&mut self, effect: Effect) -> Option<Input<E>> {
        match effect {
            Effect::ScreenSummon(surface) => {
                gary::plugin::screen::summon(&surface);
                None
            }
            Effect::ScreenHide(surface) => {
                gary::plugin::screen::hide(&surface);
                None
            }
            Effect::ScreenToggle(surface) => {
                gary::plugin::screen::toggle(&surface);
                None
            }
            Effect::TimerAfter(delay) => {
                let token = gary::plugin::timer::after(delay.value());
                Some(Input::TimerScheduled(token))
            }
            Effect::TimerCancel(token) => {
                gary::plugin::timer::cancel(token);
                None
            }
            Effect::AudioSetVolume { volume, scope } => unit_effect(
                gary::plugin::audio::set_volume(volume.value(), scope_to_wit(scope)),
            ),
            Effect::AudioSetMuted { muted, scope } => {
                unit_effect(gary::plugin::audio::set_muted(muted, scope_to_wit(scope)))
            }
            Effect::AudioSetDefaultDevice { id, scope } => unit_effect(
                gary::plugin::audio::set_default_device(&id, scope_to_wit(scope)),
            ),
            Effect::AudioLoadAirplay => match gary::plugin::audio::airplay() {
                Ok(list) => Some(Input::AirplayLoaded(
                    list.into_iter().map(airplay_from_wit).collect(),
                )),
                Err(msg) => Some(Input::EffectFailed(msg)),
            },
            Effect::AudioSelectAirplay(name) => {
                unit_effect(gary::plugin::audio::select_airplay(&name))
            }
            Effect::BrightnessSet { level, display } => unit_effect(gary::plugin::brightness::set(
                level.value(),
                display.as_deref(),
            )),
            Effect::BluetoothSetPower(enabled) => {
                unit_effect(gary::plugin::bluetooth::set_power(enabled))
            }
            Effect::BluetoothDiscover(enabled) => {
                unit_effect(gary::plugin::bluetooth::discover(enabled))
            }
            Effect::BluetoothConnect(address) => {
                unit_effect(gary::plugin::bluetooth::connect(&address))
            }
            Effect::BluetoothDisconnect(address) => {
                unit_effect(gary::plugin::bluetooth::disconnect(&address))
            }
            Effect::BluetoothPair(address) => unit_effect(gary::plugin::bluetooth::pair(&address)),
            Effect::NowPlayingControl(cmd) => unit_effect(gary::plugin::now_playing::control(
                now_playing_command_to_wit(cmd),
            )),
            Effect::NowPlayingSeek(seconds) => unit_effect(gary::plugin::now_playing::seek(
                sanitize_non_neg_f64(seconds).unwrap_or(0.0),
            )),
            Effect::WifiSetPower(enabled) => unit_effect(gary::plugin::wifi::set_power(enabled)),
            Effect::WifiScan => unit_effect(gary::plugin::wifi::scan()),
            Effect::WifiJoin { ssid, password } => {
                unit_effect(gary::plugin::wifi::join(&ssid, password.as_deref()))
            }
            Effect::WifiForget(ssid) => unit_effect(gary::plugin::wifi::forget(&ssid)),
            Effect::PowerSetAwake(mode) => {
                unit_effect(gary::plugin::power::set_awake(awake_mode_to_wit(mode)))
            }
            Effect::PowerExecute(action) => {
                unit_effect(gary::plugin::power::execute(power_action_to_wit(action)))
            }
            Effect::LogInfo(msg) => {
                gary::plugin::log::info(&msg);
                None
            }
            Effect::LogWarn(msg) => {
                gary::plugin::log::warn(&msg);
                None
            }
            Effect::LogError(msg) => {
                gary::plugin::log::error(&msg);
                None
            }
        }
    }
}

fn dispatch_logged<P: GaryPlugin>(rt: &mut Runtime<P>, input: Input<P::Event>) {
    let mut runner = WasmEffectRunner;
    if let Err(err) = rt.dispatch(input, &mut runner) {
        gary::plugin::log::error(&err.to_string());
    }
}

pub fn dispatch_render<P: GaryPlugin>(
    rt: &mut Runtime<P>,
    surface: String,
) -> Option<gary::plugin::ui::Tree> {
    match rt.render(&surface) {
        Ok(Some(tree)) => Some(tree_to_wit(tree)),
        Ok(None) => None,
        Err(err) => {
            gary::plugin::log::error(&err.to_string());
            None
        }
    }
}

pub fn dispatch_on_topic<P: GaryPlugin>(
    rt: &mut Runtime<P>,
    update: gary::plugin::events::TopicUpdate,
) {
    dispatch_logged(rt, Input::Topic(topic_from_wit(update)));
}

pub fn dispatch_on_ui_event<P: GaryPlugin>(rt: &mut Runtime<P>, ev: gary::plugin::ui::UiEvent) {
    let mut runner = WasmEffectRunner;
    if let Err(err) = rt.dispatch_ui_event(ui_event_from_wit(ev), &mut runner) {
        gary::plugin::log::error(&err.to_string());
    }
}

pub fn dispatch_on_media_key<P: GaryPlugin>(
    rt: &mut Runtime<P>,
    ev: gary::plugin::events::MediaKeyEvent,
) {
    if rt.topics().audio.is_none() {
        rt.topics_mut().audio = Some(audio_from_wit(gary::plugin::audio::latest()));
    }
    if rt.topics().brightness.is_none() {
        rt.topics_mut().brightness = Some(brightness_from_wit(gary::plugin::brightness::latest()));
    }
    dispatch_logged(rt, Input::MediaKey(media_key_from_wit(ev)));
}

pub fn dispatch_on_surface<P: GaryPlugin>(
    rt: &mut Runtime<P>,
    ev: gary::plugin::events::SurfaceEvent,
) {
    dispatch_logged(rt, Input::Surface(surface_from_wit(ev)));
}

pub fn dispatch_on_timer<P: GaryPlugin>(rt: &mut Runtime<P>, token: u64) {
    dispatch_logged(rt, Input::TimerFired(token));
}

const fn scope_to_wit(scope: Scope) -> gary::plugin::audio::Scope {
    match scope {
        Scope::Output => gary::plugin::audio::Scope::Output,
        Scope::Input => gary::plugin::audio::Scope::Input,
    }
}

const fn transport_from_wit(t: gary::plugin::audio::Transport) -> Transport {
    match t {
        gary::plugin::audio::Transport::BuiltIn => Transport::BuiltIn,
        gary::plugin::audio::Transport::Bluetooth => Transport::Bluetooth,
        gary::plugin::audio::Transport::Airplay => Transport::Airplay,
        gary::plugin::audio::Transport::Hdmi => Transport::Hdmi,
        gary::plugin::audio::Transport::DisplayPort => Transport::DisplayPort,
        gary::plugin::audio::Transport::Continuity => Transport::Continuity,
        gary::plugin::audio::Transport::Usb => Transport::Usb,
        gary::plugin::audio::Transport::Aggregate => Transport::Aggregate,
        gary::plugin::audio::Transport::VirtualDevice => Transport::VirtualDevice,
        gary::plugin::audio::Transport::Other => Transport::Other,
    }
}

const fn device_kind_from_wit(k: gary::plugin::audio::DeviceKind) -> DeviceKind {
    match k {
        gary::plugin::audio::DeviceKind::Speaker => DeviceKind::Speaker,
        gary::plugin::audio::DeviceKind::Headphones => DeviceKind::Headphones,
        gary::plugin::audio::DeviceKind::Microphone => DeviceKind::Microphone,
        gary::plugin::audio::DeviceKind::Display => DeviceKind::Display,
        gary::plugin::audio::DeviceKind::Other => DeviceKind::Other,
    }
}

fn level_from_wit(l: gary::plugin::audio::Level) -> Level {
    match l {
        gary::plugin::audio::Level::Unavailable => Level::Unavailable,
        gary::plugin::audio::Level::Muted(v) => Level::Muted(Percent::clamped(v)),
        gary::plugin::audio::Level::Active(v) => Level::Active(Percent::clamped(v)),
    }
}

fn airplay_from_wit(a: gary::plugin::audio::AirplayTarget) -> AirplayTarget {
    AirplayTarget {
        name: a.name,
        selected: a.selected,
    }
}

fn device_state_from_wit(d: gary::plugin::audio::DeviceState) -> DeviceState {
    DeviceState {
        id: d.id,
        name: d.name,
        transport: transport_from_wit(d.transport),
        kind: device_kind_from_wit(d.kind),
        level: level_from_wit(d.level),
    }
}

fn audio_from_wit(s: gary::plugin::audio::Snapshot) -> AudioSnapshot {
    AudioSnapshot {
        devices: s
            .devices
            .into_iter()
            .map(|d| DeviceSummary {
                id: d.id,
                name: d.name,
                transport: transport_from_wit(d.transport),
                kind: device_kind_from_wit(d.kind),
                output: d.output,
                input: d.input,
            })
            .collect(),
        output: s.output.map(device_state_from_wit),
        input: s.input.map(device_state_from_wit),
    }
}

fn brightness_from_wit(s: gary::plugin::brightness::Snapshot) -> BrightnessSnapshot {
    BrightnessSnapshot {
        displays: s
            .displays
            .into_iter()
            .map(|d| DisplayLevel {
                id: d.id,
                builtin: d.builtin,
                brightness: d.brightness.map(Percent::clamped),
                control: d.control,
            })
            .collect(),
    }
}

fn clock_from_wit(s: gary::plugin::clock::Snapshot) -> ClockSnapshot {
    ClockSnapshot {
        unix: s.unix,
        hour: s.hour,
        minute: s.minute,
        second: s.second,
        text: s.text,
        formatted: s.formatted,
    }
}

fn bluetooth_from_wit(s: gary::plugin::bluetooth::Snapshot) -> BluetoothSnapshot {
    BluetoothSnapshot {
        available: s.available,
        permission: s.permission,
        power: s.power,
        devices: s
            .devices
            .into_iter()
            .map(|d| BluetoothDevice {
                address: d.address,
                name: d.name,
                connected: d.connected,
                battery: d.battery,
            })
            .collect(),
        nearby: s
            .nearby
            .into_iter()
            .map(|n| BluetoothNearby {
                address: n.address,
                name: n.name,
            })
            .collect(),
    }
}

fn sanitize_non_neg_f64(raw: f64) -> Option<f64> {
    if !raw.is_finite() || raw < 0.0 {
        return None;
    }
    Some(if raw == 0.0 { 0.0 } else { raw })
}

fn power_source_from_wit(s: gary::plugin::battery::PowerSource) -> PowerSource {
    match s {
        gary::plugin::battery::PowerSource::Ac => PowerSource::Ac,
        gary::plugin::battery::PowerSource::Battery => PowerSource::Battery,
    }
}

fn battery_from_wit(s: gary::plugin::battery::Snapshot) -> BatterySnapshot {
    match s {
        gary::plugin::battery::Snapshot::Absent => BatterySnapshot::Absent,
        gary::plugin::battery::Snapshot::Present(c) => BatterySnapshot::Present(BatteryCell {
            percent: Percent::clamped(c.percent / 100.0),
            source: power_source_from_wit(c.source),
            charging: c.charging,
        }),
    }
}

fn focus_from_wit(s: gary::plugin::focus::Snapshot) -> FocusSnapshot {
    match s {
        gary::plugin::focus::Snapshot::Unavailable => FocusSnapshot::Unavailable,
        gary::plugin::focus::Snapshot::Available(m) => FocusSnapshot::Available(match m {
            gary::plugin::focus::Mode::Inactive => FocusMode::Inactive,
            gary::plugin::focus::Mode::Active(name) => FocusMode::Active(name),
        }),
    }
}

const fn now_playing_command_to_wit(cmd: NowPlayingCommand) -> gary::plugin::now_playing::Command {
    match cmd {
        NowPlayingCommand::Play => gary::plugin::now_playing::Command::Play,
        NowPlayingCommand::Pause => gary::plugin::now_playing::Command::Pause,
        NowPlayingCommand::Toggle => gary::plugin::now_playing::Command::Toggle,
        NowPlayingCommand::Next => gary::plugin::now_playing::Command::Next,
        NowPlayingCommand::Previous => gary::plugin::now_playing::Command::Previous,
    }
}

fn now_playing_from_wit(s: gary::plugin::now_playing::Snapshot) -> NowPlayingSnapshot {
    s.map(|t| NowPlayingTrack {
        title: t.title,
        artist: t.artist,
        album: t.album,
        playing: t.playing,
        elapsed_secs: t.elapsed_secs.and_then(sanitize_non_neg_f64),
        duration_secs: t.duration_secs.and_then(sanitize_non_neg_f64),
        has_artwork: t.has_artwork,
    })
}

const fn location_permission_from_wit(
    p: gary::plugin::wifi::LocationPermission,
) -> LocationPermission {
    match p {
        gary::plugin::wifi::LocationPermission::NotDetermined => LocationPermission::NotDetermined,
        gary::plugin::wifi::LocationPermission::Denied => LocationPermission::Denied,
        gary::plugin::wifi::LocationPermission::Restricted => LocationPermission::Restricted,
        gary::plugin::wifi::LocationPermission::Allowed => LocationPermission::Allowed,
    }
}

fn wifi_network_from_wit(n: gary::plugin::wifi::Network) -> WifiNetwork {
    WifiNetwork {
        ssid: n.ssid,
        bssid: n.bssid,
        rssi_dbm: n.rssi_dbm,
        noise_dbm: n.noise_dbm,
        channel: n.channel,
        secure: n.secure,
        known: n.known,
    }
}

fn wifi_from_wit(s: gary::plugin::wifi::Snapshot) -> WifiSnapshot {
    WifiSnapshot {
        radio: match s.radio {
            gary::plugin::wifi::RadioState::Unavailable => WifiRadioState::Unavailable,
            gary::plugin::wifi::RadioState::Off => WifiRadioState::Off,
            gary::plugin::wifi::RadioState::Disconnected => WifiRadioState::Disconnected,
            gary::plugin::wifi::RadioState::Connected(c) => {
                WifiRadioState::Connected(WifiConnection {
                    ssid: c.ssid,
                    rssi_dbm: c.rssi_dbm,
                    transmit_rate_mbps: c.transmit_rate_mbps.and_then(sanitize_non_neg_f64),
                })
            }
        },
        location: location_permission_from_wit(s.location),
        interface_name: s.interface_name,
    }
}

const fn awake_mode_from_wit(m: gary::plugin::power::AwakeMode) -> AwakeMode {
    match m {
        gary::plugin::power::AwakeMode::Off => AwakeMode::Off,
        gary::plugin::power::AwakeMode::System => AwakeMode::System,
        gary::plugin::power::AwakeMode::Display => AwakeMode::Display,
    }
}

const fn awake_mode_to_wit(m: AwakeMode) -> gary::plugin::power::AwakeMode {
    match m {
        AwakeMode::Off => gary::plugin::power::AwakeMode::Off,
        AwakeMode::System => gary::plugin::power::AwakeMode::System,
        AwakeMode::Display => gary::plugin::power::AwakeMode::Display,
    }
}

const fn power_action_to_wit(a: PowerAction) -> gary::plugin::power::Action {
    match a {
        PowerAction::Sleep => gary::plugin::power::Action::Sleep,
        PowerAction::Lock => gary::plugin::power::Action::Lock,
        PowerAction::Restart => gary::plugin::power::Action::Restart,
        PowerAction::ShutDown => gary::plugin::power::Action::ShutDown,
        PowerAction::LogOut => gary::plugin::power::Action::LogOut,
    }
}

fn topic_from_wit(u: gary::plugin::events::TopicUpdate) -> TopicUpdate {
    match u {
        gary::plugin::events::TopicUpdate::Clock(s) => TopicUpdate::Clock(clock_from_wit(s)),
        gary::plugin::events::TopicUpdate::Audio(s) => TopicUpdate::Audio(audio_from_wit(s)),
        gary::plugin::events::TopicUpdate::Brightness(s) => {
            TopicUpdate::Brightness(brightness_from_wit(s))
        }
        gary::plugin::events::TopicUpdate::Bluetooth(s) => {
            TopicUpdate::Bluetooth(bluetooth_from_wit(s))
        }
        gary::plugin::events::TopicUpdate::Battery(s) => TopicUpdate::Battery(battery_from_wit(s)),
        gary::plugin::events::TopicUpdate::Focus(s) => TopicUpdate::Focus(focus_from_wit(s)),
        gary::plugin::events::TopicUpdate::NowPlaying(s) => {
            TopicUpdate::NowPlaying(now_playing_from_wit(s))
        }
        gary::plugin::events::TopicUpdate::Wifi(s) => TopicUpdate::Wifi(wifi_from_wit(s)),
        gary::plugin::events::TopicUpdate::WifiScan(res) => TopicUpdate::WifiScan(
            res.map(|list| list.into_iter().map(wifi_network_from_wit).collect()),
        ),
        gary::plugin::events::TopicUpdate::PowerAwake(m) => {
            TopicUpdate::PowerAwake(awake_mode_from_wit(m))
        }
    }
}

const fn drag_phase_from_wit(phase: gary::plugin::ui::DragPhase) -> DragPhase {
    match phase {
        gary::plugin::ui::DragPhase::Start => DragPhase::Start,
        gary::plugin::ui::DragPhase::Move => DragPhase::Move,
        gary::plugin::ui::DragPhase::Commit => DragPhase::Commit,
        gary::plugin::ui::DragPhase::Cancel => DragPhase::Cancel,
    }
}

fn ui_event_from_wit(ev: gary::plugin::ui::UiEvent) -> UiEvent {
    match ev {
        gary::plugin::ui::UiEvent::Press(id) => UiEvent::Press(id),
        gary::plugin::ui::UiEvent::MiddlePress(id) => UiEvent::MiddlePress(id),
        gary::plugin::ui::UiEvent::Scroll(s) => UiEvent::Scroll {
            action: s.action,
            dy: s.dy,
        },
        gary::plugin::ui::UiEvent::Toggle(t) => UiEvent::Toggle {
            action: t.action,
            checked: t.checked,
        },
        gary::plugin::ui::UiEvent::Change(c) => UiEvent::Change {
            action: c.action,
            value: Percent::clamped(c.value),
            phase: drag_phase_from_wit(c.phase),
        },
        gary::plugin::ui::UiEvent::Select(s) => UiEvent::Select {
            action: s.action,
            index: s.index,
        },
    }
}

fn media_key_from_wit(ev: gary::plugin::events::MediaKeyEvent) -> MediaKeyEvent {
    let key = match ev.key {
        gary::plugin::events::MediaKey::VolumeUp => MediaKey::VolumeUp,
        gary::plugin::events::MediaKey::VolumeDown => MediaKey::VolumeDown,
        gary::plugin::events::MediaKey::Mute => MediaKey::Mute,
        gary::plugin::events::MediaKey::BrightnessUp => MediaKey::BrightnessUp,
        gary::plugin::events::MediaKey::BrightnessDown => MediaKey::BrightnessDown,
    };
    let mods = ev.modifiers;
    MediaKeyEvent {
        key,
        down: ev.down,
        modifiers: Modifiers {
            shift: mods.contains(gary::plugin::events::Modifiers::SHIFT),
            control: mods.contains(gary::plugin::events::Modifiers::CONTROL),
            option: mods.contains(gary::plugin::events::Modifiers::OPTION),
            command: mods.contains(gary::plugin::events::Modifiers::COMMAND),
        },
    }
}

fn surface_from_wit(ev: gary::plugin::events::SurfaceEvent) -> SurfaceEvent {
    match ev {
        gary::plugin::events::SurfaceEvent::Opened(name) => SurfaceEvent::Opened(name),
        gary::plugin::events::SurfaceEvent::Closed(name) => SurfaceEvent::Closed(name),
    }
}

const fn tone_to_wit(t: Tone) -> gary::plugin::ui::Tone {
    match t {
        Tone::Fg => gary::plugin::ui::Tone::Fg,
        Tone::FgSecondary => gary::plugin::ui::Tone::FgSecondary,
        Tone::FgMuted => gary::plugin::ui::Tone::FgMuted,
        Tone::FgFaint => gary::plugin::ui::Tone::FgFaint,
        Tone::Accent => gary::plugin::ui::Tone::Accent,
        Tone::Good => gary::plugin::ui::Tone::Good,
        Tone::Warn => gary::plugin::ui::Tone::Warn,
        Tone::Bad => gary::plugin::ui::Tone::Bad,
    }
}

const fn weight_to_wit(w: Weight) -> gary::plugin::ui::Weight {
    match w {
        Weight::Regular => gary::plugin::ui::Weight::Regular,
        Weight::Medium => gary::plugin::ui::Weight::Medium,
        Weight::Semibold => gary::plugin::ui::Weight::Semibold,
    }
}

const fn align_to_wit(a: Align) -> gary::plugin::ui::Align {
    match a {
        Align::Start => gary::plugin::ui::Align::Start,
        Align::Center => gary::plugin::ui::Align::Center,
        Align::End => gary::plugin::ui::Align::End,
    }
}

const fn justify_to_wit(j: Justify) -> gary::plugin::ui::Justify {
    match j {
        Justify::Start => gary::plugin::ui::Justify::Start,
        Justify::Center => gary::plugin::ui::Justify::Center,
        Justify::End => gary::plugin::ui::Justify::End,
        Justify::Between => gary::plugin::ui::Justify::Between,
    }
}

const fn icon_to_wit(i: Icon) -> gary::plugin::ui::Icon {
    match i {
        Icon::SpeakerSlash => gary::plugin::ui::Icon::SpeakerSlash,
        Icon::SpeakerWave1 => gary::plugin::ui::Icon::SpeakerWave1,
        Icon::SpeakerWave2 => gary::plugin::ui::Icon::SpeakerWave2,
        Icon::SpeakerWave3 => gary::plugin::ui::Icon::SpeakerWave3,
        Icon::Headphones => gary::plugin::ui::Icon::Headphones,
        Icon::AirplayAudio => gary::plugin::ui::Icon::AirplayAudio,
        Icon::BluetoothWave => gary::plugin::ui::Icon::BluetoothWave,
        Icon::Display => gary::plugin::ui::Icon::Display,
        Icon::Iphone => gary::plugin::ui::Icon::Iphone,
        Icon::Mic => gary::plugin::ui::Icon::Mic,
        Icon::HifiSpeaker => gary::plugin::ui::Icon::HifiSpeaker,
        Icon::Checkmark => gary::plugin::ui::Icon::Checkmark,
        Icon::SunMax => gary::plugin::ui::Icon::SunMax,
        Icon::SunMin => gary::plugin::ui::Icon::SunMin,
        Icon::Clock => gary::plugin::ui::Icon::Clock,
        Icon::Wifi => gary::plugin::ui::Icon::Wifi,
        Icon::BatteryFull => gary::plugin::ui::Icon::BatteryFull,
        Icon::Warning => gary::plugin::ui::Icon::Warning,
        Icon::Settings => gary::plugin::ui::Icon::Settings,
        Icon::AntennaSlash => gary::plugin::ui::Icon::AntennaSlash,
        Icon::Keyboard => gary::plugin::ui::Icon::Keyboard,
        Icon::Mouse => gary::plugin::ui::Icon::Mouse,
        Icon::Watch => gary::plugin::ui::Icon::Watch,
        Icon::Ipad => gary::plugin::ui::Icon::Ipad,
        Icon::LockShield => gary::plugin::ui::Icon::LockShield,
        Icon::WifiSlash => gary::plugin::ui::Icon::WifiSlash,
        Icon::WifiWarning => gary::plugin::ui::Icon::WifiWarning,
        Icon::Refresh => gary::plugin::ui::Icon::Refresh,
        Icon::MusicNote => gary::plugin::ui::Icon::MusicNote,
        Icon::Play => gary::plugin::ui::Icon::Play,
        Icon::Pause => gary::plugin::ui::Icon::Pause,
        Icon::Forward => gary::plugin::ui::Icon::Forward,
        Icon::Backward => gary::plugin::ui::Icon::Backward,
        Icon::Battery75 => gary::plugin::ui::Icon::Battery75,
        Icon::Battery50 => gary::plugin::ui::Icon::Battery50,
        Icon::Battery25 => gary::plugin::ui::Icon::Battery25,
        Icon::Battery0 => gary::plugin::ui::Icon::Battery0,
        Icon::BatteryCharging => gary::plugin::ui::Icon::BatteryCharging,
        Icon::Bolt => gary::plugin::ui::Icon::Bolt,
        Icon::Moon => gary::plugin::ui::Icon::Moon,
        Icon::CupSaucer => gary::plugin::ui::Icon::CupSaucer,
        Icon::Lock => gary::plugin::ui::Icon::Lock,
        Icon::Power => gary::plugin::ui::Icon::Power,
        Icon::RotateCcw => gary::plugin::ui::Icon::RotateCcw,
    }
}

fn node_to_wit(node: UiNode) -> gary::plugin::ui::Node {
    match node {
        UiNode::BarPill(p) => gary::plugin::ui::Node::BarPill(gary::plugin::ui::BarPillProps {
            label: p.label,
            active: p.active,
            gap: p.gap,
            px: p.px,
            on_press: p.on_press,
            on_middle_press: p.on_middle_press,
            on_scroll: p.on_scroll,
            children: p.children,
        }),
        UiNode::Popover(p) => gary::plugin::ui::Node::Popover(gary::plugin::ui::PopoverProps {
            width: p.width,
            animate: p.animate,
            children: p.children,
        }),
        UiNode::OsdPill(p) => gary::plugin::ui::Node::OsdPill(gary::plugin::ui::OsdPillProps {
            width: p.width,
            children: p.children,
        }),
        UiNode::PanelHeader(p) => {
            gary::plugin::ui::Node::PanelHeader(gary::plugin::ui::PanelHeaderProps {
                title: p.title,
                subtitle: p.subtitle,
                trailing: p.trailing,
            })
        }
        UiNode::SectionLabel(s) => gary::plugin::ui::Node::SectionLabel(s),
        UiNode::Hairline => gary::plugin::ui::Node::Hairline,
        UiNode::ListRow(p) => gary::plugin::ui::Node::ListRow(gary::plugin::ui::ListRowProps {
            label: p.label,
            icon: p.icon.map(icon_to_wit),
            icon_tone: p.icon_tone.map(tone_to_wit),
            meta: p.meta,
            trailing: p.trailing,
            selected: p.selected,
            disabled: p.disabled,
            on_press: p.on_press,
        }),
        UiNode::Slider(p) => gary::plugin::ui::Node::Slider(gary::plugin::ui::SliderProps {
            value: p.value.value(),
            label: p.label,
            disabled: p.disabled,
            tone: p.tone.map(tone_to_wit),
            on_change: p.on_change,
        }),
        UiNode::ToggleSwitch(p) => {
            gary::plugin::ui::Node::ToggleSwitch(gary::plugin::ui::SwitchProps {
                checked: p.checked,
                label: p.label,
                disabled: p.disabled,
                on_toggle: p.on_toggle,
            })
        }
        UiNode::IconButton(p) => {
            gary::plugin::ui::Node::IconButton(gary::plugin::ui::IconButtonProps {
                icon: icon_to_wit(p.icon),
                label: p.label,
                active: p.active,
                tone: p.tone.map(tone_to_wit),
                size: p.size,
                icon_size: p.icon_size,
                round: p.round,
                on_press: p.on_press,
            })
        }
        UiNode::ProgressTrack(p) => {
            gary::plugin::ui::Node::ProgressTrack(gary::plugin::ui::ProgressTrackProps {
                value: p.value.value(),
                width: p.width,
                muted: p.muted,
                tone: p.tone.map(tone_to_wit),
            })
        }
        UiNode::EmptyState(p) => {
            gary::plugin::ui::Node::EmptyState(gary::plugin::ui::EmptyStateProps {
                icon: icon_to_wit(p.icon),
                message: p.message,
                action_label: p.action_label,
                on_action: p.on_action,
            })
        }
        UiNode::Segmented(p) => {
            gary::plugin::ui::Node::Segmented(gary::plugin::ui::SegmentedProps {
                options: p.options,
                selected: p.selected,
                disabled: p.disabled,
                on_select: p.on_select,
            })
        }
        UiNode::NowPlayingArtwork(p) => {
            gary::plugin::ui::Node::NowPlayingArtwork(gary::plugin::ui::ArtworkProps {
                size: p.size,
                radius: p.radius,
            })
        }
        UiNode::Symbol(p) => gary::plugin::ui::Node::Symbol(gary::plugin::ui::SymbolProps {
            icon: icon_to_wit(p.icon),
            size: p.size,
            tone: p.tone.map(tone_to_wit),
        }),
        UiNode::Label(p) => gary::plugin::ui::Node::Label(gary::plugin::ui::LabelProps {
            text: p.text,
            size: p.size,
            weight: p.weight.map(weight_to_wit),
            tone: p.tone.map(tone_to_wit),
            tabular: p.tabular,
            align: p.align.map(align_to_wit),
            width: p.width,
            truncate: p.truncate,
        }),
        UiNode::Row(p) => gary::plugin::ui::Node::Row(gary::plugin::ui::StackProps {
            gap: p.gap,
            align: p.align.map(align_to_wit),
            justify: p.justify.map(justify_to_wit),
            children: p.children,
        }),
        UiNode::Col(p) => gary::plugin::ui::Node::Col(gary::plugin::ui::StackProps {
            gap: p.gap,
            align: p.align.map(align_to_wit),
            justify: p.justify.map(justify_to_wit),
            children: p.children,
        }),
        UiNode::Spacer => gary::plugin::ui::Node::Spacer,
    }
}

fn tree_to_wit(tree: UiTree) -> gary::plugin::ui::Tree {
    gary::plugin::ui::Tree {
        nodes: tree.nodes.into_iter().map(node_to_wit).collect(),
        root: tree.root,
    }
}
