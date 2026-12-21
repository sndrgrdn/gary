//! Conversions between generated WIT domain/event types and pure SDK types.

use crate::domain::{
    AirplayTarget, AudioSnapshot, AwakeMode, BatteryCell, BatterySnapshot, BluetoothDevice,
    BluetoothNearby, BluetoothPermission, BluetoothPowered, BluetoothRadioState, BluetoothSnapshot,
    BrightnessSnapshot, ClockSnapshot, DeviceKind, DeviceState, DeviceSummary, DisplayLevel,
    FocusMode, FocusSnapshot, Level, LocationPermission, MediaKey, MediaKeyEvent, Modifiers,
    NonNegF64, NowPlayingCommand, NowPlayingSnapshot, NowPlayingTrack, Percent, PowerAction,
    PowerSource, Scope, SurfaceEvent, TopicUpdate, Transport, WifiConnection, WifiNetwork,
    WifiRadioState, WifiSnapshot,
};

use super::gary::plugin::{
    audio as wit_audio, battery as wit_battery, bluetooth as wit_bt, brightness as wit_brightness,
    clock as wit_clock, events as wit_events, focus as wit_focus, now_playing as wit_np,
    power as wit_power, wifi as wit_wifi,
};
use super::helpers::map_enum;

map_enum!(pub(super) scope_to_wit: Scope => wit_audio::Scope {
    Output,
    Input,
});

map_enum!(transport_from_wit: wit_audio::Transport => Transport {
    BuiltIn,
    Bluetooth,
    Airplay,
    Hdmi,
    DisplayPort,
    Continuity,
    Usb,
    Aggregate,
    VirtualDevice,
    Other,
});

map_enum!(device_kind_from_wit: wit_audio::DeviceKind => DeviceKind {
    Speaker,
    Headphones,
    Microphone,
    Display,
    Other,
});

map_enum!(bluetooth_permission_from_wit: wit_bt::Permission => BluetoothPermission {
    Unknown,
    Denied,
    Restricted,
    Allowed,
});

map_enum!(power_source_from_wit: wit_battery::PowerSource => PowerSource {
    Ac,
    Battery,
});

map_enum!(pub(super) now_playing_command_to_wit: NowPlayingCommand => wit_np::Command {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
});

map_enum!(location_permission_from_wit: wit_wifi::LocationPermission => LocationPermission {
    NotDetermined,
    Denied,
    Restricted,
    Allowed,
});

map_enum!(awake_mode_from_wit: wit_power::AwakeMode => AwakeMode {
    Off,
    System,
    Display,
});

map_enum!(pub(super) awake_mode_to_wit: AwakeMode => wit_power::AwakeMode {
    Off,
    System,
    Display,
});

map_enum!(pub(super) power_action_to_wit: PowerAction => wit_power::Action {
    Sleep,
    Lock,
    Restart,
    ShutDown,
    LogOut,
});

map_enum!(media_key_kind_from_wit: wit_events::MediaKey => MediaKey {
    VolumeUp,
    VolumeDown,
    Mute,
    BrightnessUp,
    BrightnessDown,
});

fn level_from_wit(l: wit_audio::Level) -> Level {
    match l {
        wit_audio::Level::Unavailable => Level::Unavailable,
        wit_audio::Level::Muted(v) => Level::Muted(Percent::clamped(v)),
        wit_audio::Level::Active(v) => Level::Active(Percent::clamped(v)),
    }
}

fn airplay_from_wit(a: wit_audio::AirplayTarget) -> AirplayTarget {
    AirplayTarget {
        name: a.name,
        selected: a.selected,
    }
}

fn device_state_from_wit(d: wit_audio::DeviceState) -> DeviceState {
    DeviceState {
        id: d.id,
        name: d.name,
        transport: transport_from_wit(d.transport),
        kind: device_kind_from_wit(d.kind),
        level: level_from_wit(d.level),
    }
}

fn audio_from_wit(s: wit_audio::Snapshot) -> AudioSnapshot {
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

fn brightness_from_wit(s: wit_brightness::Snapshot) -> BrightnessSnapshot {
    BrightnessSnapshot {
        displays: s
            .displays
            .into_iter()
            .map(|d| DisplayLevel {
                id: d.id,
                builtin: d.builtin,
                brightness: d.brightness.filter(|v| v.is_finite()).map(Percent::clamped),
                control: d.control,
            })
            .collect(),
    }
}

fn clock_from_wit(s: wit_clock::Snapshot) -> ClockSnapshot {
    ClockSnapshot {
        unix: s.unix,
        hour: s.hour,
        minute: s.minute,
        second: s.second,
        text: s.text,
        formatted: s.formatted,
    }
}

fn bluetooth_from_wit(s: wit_bt::Snapshot) -> BluetoothSnapshot {
    let radio = match s.radio {
        wit_bt::RadioState::Unavailable => BluetoothRadioState::Unavailable,
        wit_bt::RadioState::Off => BluetoothRadioState::Off,
        wit_bt::RadioState::On(p) => BluetoothRadioState::On(BluetoothPowered {
            devices: p
                .devices
                .into_iter()
                .map(|d| BluetoothDevice {
                    address: d.address,
                    name: d.name,
                    connected: d.connected,
                    battery: d.battery,
                })
                .collect(),
            nearby: p
                .nearby
                .into_iter()
                .map(|n| BluetoothNearby {
                    address: n.address,
                    name: n.name,
                })
                .collect(),
        }),
    };
    BluetoothSnapshot {
        radio,
        permission: bluetooth_permission_from_wit(s.permission),
    }
}

fn battery_from_wit(s: wit_battery::Snapshot) -> BatterySnapshot {
    match s {
        wit_battery::Snapshot::Absent => BatterySnapshot::Absent,
        wit_battery::Snapshot::Present(c) => BatterySnapshot::Present(BatteryCell {
            percent: Percent::clamped(c.percent),
            source: power_source_from_wit(c.source),
            charging: c.charging,
        }),
    }
}

fn focus_from_wit(s: wit_focus::Snapshot) -> FocusSnapshot {
    match s {
        wit_focus::Snapshot::Unavailable => FocusSnapshot::Unavailable,
        wit_focus::Snapshot::Available(m) => FocusSnapshot::Available(match m {
            wit_focus::Mode::Inactive => FocusMode::Inactive,
            wit_focus::Mode::Active(name) => FocusMode::Active(name),
        }),
    }
}

fn now_playing_from_wit(s: wit_np::Snapshot) -> NowPlayingSnapshot {
    s.map(|t| NowPlayingTrack {
        title: t.title,
        artist: t.artist,
        album: t.album,
        playing: t.playing,
        elapsed_secs: t.elapsed_secs.and_then(NonNegF64::new),
        duration_secs: t.duration_secs.and_then(NonNegF64::new),
        has_artwork: t.has_artwork,
    })
}

fn wifi_network_from_wit(n: wit_wifi::Network) -> WifiNetwork {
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

fn wifi_from_wit(s: wit_wifi::Snapshot) -> WifiSnapshot {
    WifiSnapshot {
        radio: match s.radio {
            wit_wifi::RadioState::Unavailable => WifiRadioState::Unavailable,
            wit_wifi::RadioState::Off => WifiRadioState::Off,
            wit_wifi::RadioState::Disconnected => WifiRadioState::Disconnected,
            wit_wifi::RadioState::Connected(c) => WifiRadioState::Connected(WifiConnection {
                ssid: c.ssid,
                rssi_dbm: c.rssi_dbm,
                transmit_rate_mbps: c.transmit_rate_mbps.and_then(NonNegF64::new),
            }),
        },
        location: location_permission_from_wit(s.location),
        interface_name: s.interface_name,
    }
}

pub(super) fn topic_from_wit(u: wit_events::TopicUpdate) -> TopicUpdate {
    match u {
        wit_events::TopicUpdate::Clock(s) => TopicUpdate::Clock(clock_from_wit(s)),
        wit_events::TopicUpdate::Audio(s) => TopicUpdate::Audio(audio_from_wit(s)),
        wit_events::TopicUpdate::AirplayTargets(res) => TopicUpdate::AirplayTargets(
            res.map(|list| list.into_iter().map(airplay_from_wit).collect()),
        ),
        wit_events::TopicUpdate::Brightness(s) => TopicUpdate::Brightness(brightness_from_wit(s)),
        wit_events::TopicUpdate::Bluetooth(s) => TopicUpdate::Bluetooth(bluetooth_from_wit(s)),
        wit_events::TopicUpdate::Battery(s) => TopicUpdate::Battery(battery_from_wit(s)),
        wit_events::TopicUpdate::Focus(s) => TopicUpdate::Focus(focus_from_wit(s)),
        wit_events::TopicUpdate::NowPlaying(s) => TopicUpdate::NowPlaying(now_playing_from_wit(s)),
        wit_events::TopicUpdate::Wifi(s) => TopicUpdate::Wifi(wifi_from_wit(s)),
        wit_events::TopicUpdate::WifiScan(res) => TopicUpdate::WifiScan(
            res.map(|list| list.into_iter().map(wifi_network_from_wit).collect()),
        ),
        wit_events::TopicUpdate::PowerAwake(m) => TopicUpdate::PowerAwake(awake_mode_from_wit(m)),
    }
}

pub(super) fn media_key_from_wit(ev: wit_events::MediaKeyEvent) -> MediaKeyEvent {
    let mods = ev.modifiers;
    MediaKeyEvent {
        key: media_key_kind_from_wit(ev.key),
        down: ev.down,
        modifiers: Modifiers {
            shift: mods.contains(wit_events::Modifiers::SHIFT),
            control: mods.contains(wit_events::Modifiers::CONTROL),
            option: mods.contains(wit_events::Modifiers::OPTION),
            command: mods.contains(wit_events::Modifiers::COMMAND),
        },
    }
}

pub(super) fn surface_from_wit(ev: wit_events::SurfaceEvent) -> SurfaceEvent {
    match ev {
        wit_events::SurfaceEvent::Opened(name) => SurfaceEvent::Opened(name),
        wit_events::SurfaceEvent::Closed(name) => SurfaceEvent::Closed(name),
    }
}
