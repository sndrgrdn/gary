//! Pure boundary conversions from `gary_types` platform DTOs into typed WIT values.

use gary_types::platform::{
    AirPlayTarget, AudioDeviceState, AudioDeviceSummary, AudioScope, AudioSnapshot, AwakeMode,
    BatterySnapshot, BluetoothSnapshot, BrightnessSnapshot, FocusSnapshot, MediaCommand,
    NowPlayingSnapshot, PowerAction, WifiNetwork, WifiSnapshot,
};
use gary_types::{MediaKey, Modifiers, TopicPayload};

use crate::slot::gary::plugin::{
    audio, battery, bluetooth, brightness, clock, events, focus, now_playing, power, wifi,
};

pub(crate) fn classify_transport(raw: &str) -> audio::Transport {
    match raw.trim().to_ascii_lowercase().as_str() {
        "built-in" | "builtin" => audio::Transport::BuiltIn,
        "bluetooth" => audio::Transport::Bluetooth,
        "airplay" => audio::Transport::Airplay,
        "hdmi" => audio::Transport::Hdmi,
        "displayport" | "display-port" => audio::Transport::DisplayPort,
        "continuity" => audio::Transport::Continuity,
        "usb" => audio::Transport::Usb,
        "aggregate" => audio::Transport::Aggregate,
        "virtual" | "virtual-device" => audio::Transport::VirtualDevice,
        _ => audio::Transport::Other,
    }
}

pub(crate) fn classify_device_kind(
    name: &str,
    transport: audio::Transport,
    input: bool,
) -> audio::DeviceKind {
    let lower = name.to_ascii_lowercase();
    if ["airpods", "headphone", "beats", "bose", "sony wh", "earbud"]
        .iter()
        .any(|kw| lower.contains(kw))
    {
        return audio::DeviceKind::Headphones;
    }
    if matches!(
        transport,
        audio::Transport::Hdmi | audio::Transport::DisplayPort
    ) {
        return audio::DeviceKind::Display;
    }
    if input {
        return audio::DeviceKind::Microphone;
    }
    if ["speaker", "macbook", "built-in", "internal", "homepod"]
        .iter()
        .any(|kw| lower.contains(kw))
    {
        return audio::DeviceKind::Speaker;
    }
    audio::DeviceKind::Other
}

fn to_level(volume: Option<f32>, muted: Option<bool>) -> audio::Level {
    let Some(v) = volume else {
        return audio::Level::Unavailable;
    };
    let clamped = crate::clamp_unit(v);
    if muted.unwrap_or(false) {
        audio::Level::Muted(clamped)
    } else {
        audio::Level::Active(clamped)
    }
}

pub(crate) fn audio_scope_from_wit(scope: audio::Scope) -> AudioScope {
    match scope {
        audio::Scope::Output => AudioScope::Output,
        audio::Scope::Input => AudioScope::Input,
    }
}

pub(crate) fn airplay_to_wit(target: AirPlayTarget) -> audio::AirplayTarget {
    audio::AirplayTarget {
        name: target.name,
        selected: target.selected,
    }
}

fn device_summary_to_wit(d: AudioDeviceSummary) -> audio::DeviceSummary {
    let transport = classify_transport(&d.transport);
    let kind = classify_device_kind(&d.name, transport, d.input && !d.output);
    audio::DeviceSummary {
        id: d.id,
        name: d.name,
        transport,
        kind,
        output: d.output,
        input: d.input,
    }
}

fn device_state_to_wit(d: AudioDeviceState, input_only: bool) -> audio::DeviceState {
    let transport = classify_transport(&d.transport);
    let kind = classify_device_kind(&d.name, transport, input_only);
    let level = to_level(d.volume, d.muted);
    audio::DeviceState {
        id: d.id,
        name: d.name,
        transport,
        kind,
        level,
    }
}

pub(crate) fn audio_snapshot_to_wit(s: AudioSnapshot) -> audio::Snapshot {
    audio::Snapshot {
        devices: s.devices.into_iter().map(device_summary_to_wit).collect(),
        output: s.output.map(|d| device_state_to_wit(d, false)),
        input: s.input.map(|d| device_state_to_wit(d, true)),
    }
}

pub(crate) fn brightness_snapshot_to_wit(s: BrightnessSnapshot) -> brightness::Snapshot {
    brightness::Snapshot {
        displays: s
            .displays
            .into_iter()
            .map(|d| brightness::DisplayLevel {
                id: d.id,
                builtin: d.builtin,
                brightness: d.brightness,
                control: d.control,
            })
            .collect(),
    }
}

pub(crate) fn bluetooth_snapshot_to_wit(s: BluetoothSnapshot) -> bluetooth::Snapshot {
    bluetooth::Snapshot {
        available: s.available,
        permission: s.permission,
        power: s.power,
        devices: s
            .devices
            .into_iter()
            .map(|d| bluetooth::Device {
                address: d.address,
                name: d.name,
                connected: d.connected,
                battery: d.battery,
            })
            .collect(),
        nearby: s
            .nearby
            .into_iter()
            .map(|n| bluetooth::NearbyDevice {
                address: n.address,
                name: n.name,
            })
            .collect(),
    }
}

pub(crate) fn battery_snapshot_to_wit(s: BatterySnapshot) -> battery::Snapshot {
    if !s.present {
        return battery::Snapshot::Absent;
    }
    let percent = s
        .percent
        .filter(|p| p.is_finite())
        .unwrap_or(0.0)
        .clamp(0.0, 100.0) as f32;
    let source = match s.source.trim().to_ascii_lowercase().as_str() {
        "battery" | "batt" | "ups" => battery::PowerSource::Battery,
        _ => battery::PowerSource::Ac,
    };
    battery::Snapshot::Present(battery::Cell {
        percent,
        source,
        charging: s.charging,
    })
}

pub(crate) fn focus_snapshot_to_wit(s: FocusSnapshot) -> focus::Snapshot {
    if !s.available {
        return focus::Snapshot::Unavailable;
    }
    if !s.active {
        return focus::Snapshot::Available(focus::Mode::Inactive);
    }
    let label = s
        .name
        .as_deref()
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .or_else(|| s.mode.as_deref().map(str::trim).filter(|x| !x.is_empty()))
        .unwrap_or("Focus")
        .to_owned();
    focus::Snapshot::Available(focus::Mode::Active(label))
}

fn sanitize_non_neg_f64(value: Option<f64>) -> Option<f64> {
    value.filter(|x| x.is_finite() && *x >= 0.0)
}

pub(crate) fn now_playing_snapshot_to_wit(s: NowPlayingSnapshot) -> now_playing::Snapshot {
    let title = s
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())?
        .to_owned();
    Some(now_playing::Track {
        title,
        artist: s.artist,
        album: s.album,
        playing: s.is_playing,
        elapsed_secs: sanitize_non_neg_f64(s.elapsed),
        duration_secs: sanitize_non_neg_f64(s.duration),
        has_artwork: s.artwork.as_deref().is_some_and(|x| !x.is_empty()),
    })
}

pub(crate) const fn now_playing_command_from_wit(cmd: now_playing::Command) -> MediaCommand {
    match cmd {
        now_playing::Command::Play => MediaCommand::Play,
        now_playing::Command::Pause => MediaCommand::Pause,
        now_playing::Command::Toggle => MediaCommand::Toggle,
        now_playing::Command::Next => MediaCommand::Next,
        now_playing::Command::Previous => MediaCommand::Previous,
    }
}

/// Converts a `gary_types::platform::WifiNetwork` into its WIT `wifi::Network` representation.
#[must_use]
pub fn wifi_network_to_wit(n: WifiNetwork) -> wifi::Network {
    wifi::Network {
        ssid: n.ssid.unwrap_or_default(),
        bssid: n.bssid,
        rssi_dbm: n.rssi,
        noise_dbm: n.noise,
        channel: n.channel,
        secure: n.secure,
        known: n.known,
    }
}

pub(crate) fn wifi_snapshot_to_wit(s: WifiSnapshot) -> wifi::Snapshot {
    let location = match s.location.trim().to_ascii_lowercase().as_str() {
        "allowed" | "authorized" | "authorizedalways" | "authorizedwheninuse" => {
            wifi::LocationPermission::Allowed
        }
        "denied" => wifi::LocationPermission::Denied,
        "restricted" => wifi::LocationPermission::Restricted,
        _ => wifi::LocationPermission::NotDetermined,
    };
    let powered = s.power.unwrap_or(s.powered);
    let radio = if !s.available {
        wifi::RadioState::Unavailable
    } else if !powered {
        wifi::RadioState::Off
    } else if s.connected || s.ssid.as_deref().is_some_and(|x| !x.trim().is_empty()) {
        wifi::RadioState::Connected(wifi::Connection {
            ssid: s.ssid,
            rssi_dbm: s.rssi,
            transmit_rate_mbps: sanitize_non_neg_f64(s.transmit_rate),
        })
    } else {
        wifi::RadioState::Disconnected
    };
    wifi::Snapshot {
        radio,
        location,
        interface_name: s.interface,
    }
}

/// Converts a `gary_types::AwakeMode` into its WIT `power::AwakeMode` representation.
#[must_use]
pub const fn awake_mode_to_wit(mode: AwakeMode) -> power::AwakeMode {
    match mode {
        AwakeMode::Off => power::AwakeMode::Off,
        AwakeMode::System => power::AwakeMode::System,
        AwakeMode::Display => power::AwakeMode::Display,
    }
}

pub(crate) const fn awake_mode_from_wit(mode: power::AwakeMode) -> AwakeMode {
    match mode {
        power::AwakeMode::Off => AwakeMode::Off,
        power::AwakeMode::System => AwakeMode::System,
        power::AwakeMode::Display => AwakeMode::Display,
    }
}

pub(crate) const fn power_action_from_wit(action: power::Action) -> PowerAction {
    match action {
        power::Action::Sleep => PowerAction::Sleep,
        power::Action::Lock => PowerAction::Lock,
        power::Action::Restart => PowerAction::Restart,
        power::Action::ShutDown => PowerAction::ShutDown,
        power::Action::LogOut => PowerAction::LogOut,
    }
}

/// Converts a `gary_types::TopicPayload` to a WIT `TopicUpdate` for topics defined in `wit/gary.wit`.
#[must_use]
pub fn topic_update_from_payload(payload: &TopicPayload) -> Option<events::TopicUpdate> {
    match payload {
        TopicPayload::Clock(c) => Some(events::TopicUpdate::Clock(clock::Snapshot {
            unix: c.unix,
            hour: c.hour,
            minute: c.minute,
            second: c.second,
            text: c.text.to_string(),
            formatted: c.formatted.to_string(),
        })),
        TopicPayload::Audio(a) => Some(events::TopicUpdate::Audio(audio_snapshot_to_wit(
            a.as_ref().clone(),
        ))),
        TopicPayload::Brightness(b) => Some(events::TopicUpdate::Brightness(
            brightness_snapshot_to_wit(b.as_ref().clone()),
        )),
        TopicPayload::Bluetooth(b) => Some(events::TopicUpdate::Bluetooth(
            bluetooth_snapshot_to_wit(b.as_ref().clone()),
        )),
        TopicPayload::Battery(b) => Some(events::TopicUpdate::Battery(battery_snapshot_to_wit(
            b.as_ref().clone(),
        ))),
        TopicPayload::Focus(f) => Some(events::TopicUpdate::Focus(focus_snapshot_to_wit(
            f.as_ref().clone(),
        ))),
        TopicPayload::NowPlaying(np) => Some(events::TopicUpdate::NowPlaying(
            now_playing_snapshot_to_wit(np.as_ref().clone()),
        )),
        TopicPayload::Wifi(w) => Some(events::TopicUpdate::Wifi(wifi_snapshot_to_wit(
            w.as_ref().clone(),
        ))),
        TopicPayload::Apps(_)
        | TopicPayload::Calendar(_)
        | TopicPayload::Clipboard(_)
        | TopicPayload::Dock(_)
        | TopicPayload::NotificationsEmpty
        | TopicPayload::Screen(_)
        | TopicPayload::Session(_)
        | TopicPayload::System(_)
        | TopicPayload::Tray(_)
        | TopicPayload::Json(_) => None,
    }
}

/// Converts a `gary_types` media key event to a WIT `MediaKeyEvent` when supported by `wit/gary.wit`.
#[must_use]
pub fn media_key_event_from_gary(
    key: MediaKey,
    down: bool,
    modifiers: Modifiers,
) -> Option<events::MediaKeyEvent> {
    let wit_key = match key {
        MediaKey::VolumeUp => events::MediaKey::VolumeUp,
        MediaKey::VolumeDown => events::MediaKey::VolumeDown,
        MediaKey::Mute => events::MediaKey::Mute,
        MediaKey::BrightnessUp => events::MediaKey::BrightnessUp,
        MediaKey::BrightnessDown => events::MediaKey::BrightnessDown,
        MediaKey::Play
        | MediaKey::Next
        | MediaKey::Previous
        | MediaKey::IlluminationUp
        | MediaKey::IlluminationDown => return None,
    };
    let mut wit_mods = events::Modifiers::empty();
    if modifiers.contains(Modifiers::SHIFT) {
        wit_mods |= events::Modifiers::SHIFT;
    }
    if modifiers.contains(Modifiers::CTRL) {
        wit_mods |= events::Modifiers::CONTROL;
    }
    if modifiers.contains(Modifiers::ALT) {
        wit_mods |= events::Modifiers::OPTION;
    }
    if modifiers.contains(Modifiers::CMD) {
        wit_mods |= events::Modifiers::COMMAND;
    }
    Some(events::MediaKeyEvent {
        key: wit_key,
        down,
        modifiers: wit_mods,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    #[test]
    fn classifies_transport_and_device_kind() {
        assert_eq!(classify_transport("Built-In"), audio::Transport::BuiltIn);
        assert_eq!(classify_transport("bluetooth"), audio::Transport::Bluetooth);
        assert_eq!(classify_transport("airplay"), audio::Transport::Airplay);
        assert_eq!(classify_transport("hdmi"), audio::Transport::Hdmi);
        assert_eq!(classify_transport("unknown"), audio::Transport::Other);

        assert_eq!(
            classify_device_kind("AirPods Pro", audio::Transport::Bluetooth, false),
            audio::DeviceKind::Headphones
        );
        assert_eq!(
            classify_device_kind("Studio Display", audio::Transport::DisplayPort, false),
            audio::DeviceKind::Display
        );
        assert_eq!(
            classify_device_kind("MacBook Pro Microphone", audio::Transport::BuiltIn, true),
            audio::DeviceKind::Microphone
        );
        assert_eq!(
            classify_device_kind("MacBook Pro Speakers", audio::Transport::BuiltIn, false),
            audio::DeviceKind::Speaker
        );
    }

    #[tear_pbt::test]
    fn to_level_clamps_finite_and_zeros_non_finite() {
        let g = gens::tuple((
            gens::option(gens::constant_from([
                -10.0_f32,
                -0.0,
                0.0,
                0.25,
                0.5,
                1.0,
                2.5,
                f32::NAN,
                f32::INFINITY,
                f32::NEG_INFINITY,
            ])),
            gens::option(gens::bool()),
        ));
        property(g, |_cx, (volume, muted)| {
            let level = to_level(volume, muted);
            match (volume, muted) {
                (None, _) => prop_assert!(matches!(level, audio::Level::Unavailable)),
                (Some(v), Some(true)) => match level {
                    audio::Level::Muted(out) => {
                        prop_assert!(out.is_finite() && (0.0..=1.0).contains(&out));
                        if !v.is_finite() {
                            prop_assert_eq!(out, 0.0);
                        }
                    }
                    audio::Level::Unavailable | audio::Level::Active(_) => {
                        prop_assert!(false, "expected Muted");
                    }
                },
                (Some(v), Some(false) | None) => match level {
                    audio::Level::Active(out) => {
                        prop_assert!(out.is_finite() && (0.0..=1.0).contains(&out));
                        if !v.is_finite() {
                            prop_assert_eq!(out, 0.0);
                        }
                    }
                    audio::Level::Unavailable | audio::Level::Muted(_) => {
                        prop_assert!(false, "expected Active");
                    }
                },
            }
        })
        .check();
    }

    #[test]
    fn converts_topic_payload_and_media_key_boundaries() {
        let clock = TopicPayload::Clock(gary_types::topic_payload::ClockSnapshot {
            unix: 100,
            hour: 9,
            minute: 41,
            second: 0,
            text: "09:41".into(),
            formatted: "09:41".into(),
        });
        assert!(matches!(
            topic_update_from_payload(&clock),
            Some(events::TopicUpdate::Clock(c)) if c.formatted == "09:41"
        ));
        assert!(topic_update_from_payload(&TopicPayload::NotificationsEmpty).is_none());

        let mods = Modifiers::SHIFT.union(Modifiers::ALT);
        let ev = media_key_event_from_gary(MediaKey::VolumeUp, true, mods).expect("mapped");
        assert!(ev.down);
        assert!(ev.modifiers.contains(events::Modifiers::SHIFT));
        assert!(ev.modifiers.contains(events::Modifiers::OPTION));
        assert!(!ev.modifiers.contains(events::Modifiers::COMMAND));
        assert!(media_key_event_from_gary(MediaKey::Play, true, Modifiers::NONE).is_none());
    }

    #[tear_pbt::test]
    fn battery_percent_clamps_finite_and_zeros_non_finite() {
        let g = gens::tuple((
            gens::bool(),
            gens::option(gens::constant_from([
                -50.0_f64,
                0.0,
                42.5,
                100.0,
                150.0,
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY,
            ])),
            gens::constant_from(["ac", "battery", "ups", "unknown"]),
        ));
        property(g, |_cx, (present, percent, source)| {
            let out = battery_snapshot_to_wit(BatterySnapshot {
                present,
                percent,
                charging: false,
                source: source.to_owned(),
            });
            if !present {
                prop_assert!(matches!(out, battery::Snapshot::Absent));
            } else {
                match out {
                    battery::Snapshot::Present(cell) => {
                        prop_assert!(
                            cell.percent.is_finite() && (0.0..=100.0).contains(&cell.percent)
                        );
                        if percent.is_none_or(|p| !p.is_finite()) {
                            prop_assert_eq!(cell.percent, 0.0);
                        }
                    }
                    battery::Snapshot::Absent => prop_assert!(false, "expected Present"),
                }
            }
        })
        .check();
    }

    #[tear_pbt::test]
    fn now_playing_and_wifi_sanitize_non_finite_values() {
        let g = gens::option(gens::constant_from([
            -5.0_f64,
            0.0,
            12.5,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ]));
        property(g, |_cx, val| {
            let np = now_playing_snapshot_to_wit(NowPlayingSnapshot {
                title: Some("Track".to_owned()),
                elapsed: val,
                duration: val,
                is_playing: true,
                ..NowPlayingSnapshot::default()
            });
            match np {
                Some(t) => {
                    prop_assert!(t.elapsed_secs.is_none_or(|x| x.is_finite() && x >= 0.0));
                    prop_assert!(t.duration_secs.is_none_or(|x| x.is_finite() && x >= 0.0));
                }
                None => prop_assert!(false, "expected Some(track)"),
            }

            let wf = wifi_snapshot_to_wit(WifiSnapshot {
                available: true,
                powered: true,
                connected: true,
                ssid: Some("Home".to_owned()),
                transmit_rate: val,
                ..WifiSnapshot::default()
            });
            if let wifi::RadioState::Connected(conn) = wf.radio {
                prop_assert!(
                    conn.transmit_rate_mbps
                        .is_none_or(|x| x.is_finite() && x >= 0.0)
                );
            } else {
                prop_assert!(false, "expected Connected");
            }
        })
        .check();
    }

    #[test]
    fn converts_wave1_topic_payloads_and_empty_titles() {
        let empty_np = TopicPayload::NowPlaying(std::sync::Arc::new(NowPlayingSnapshot {
            title: Some("   ".to_owned()),
            ..NowPlayingSnapshot::default()
        }));
        assert!(matches!(
            topic_update_from_payload(&empty_np),
            Some(events::TopicUpdate::NowPlaying(None))
        ));
        let focus = TopicPayload::Focus(std::sync::Arc::new(FocusSnapshot {
            available: true,
            active: true,
            mode: Some("dnd".to_owned()),
            name: Some("Do Not Disturb".to_owned()),
        }));
        assert!(matches!(
            topic_update_from_payload(&focus),
            Some(events::TopicUpdate::Focus(focus::Snapshot::Available(
                focus::Mode::Active(name)
            ))) if name == "Do Not Disturb"
        ));
        let wifi = TopicPayload::Wifi(std::sync::Arc::new(WifiSnapshot {
            available: true,
            powered: false,
            power: Some(true),
            connected: false,
            location: "denied".to_owned(),
            ..WifiSnapshot::default()
        }));
        assert!(matches!(
            topic_update_from_payload(&wifi),
            Some(events::TopicUpdate::Wifi(w))
                if matches!(w.radio, wifi::RadioState::Disconnected)
                    && matches!(w.location, wifi::LocationPermission::Denied)
        ));
    }
}
