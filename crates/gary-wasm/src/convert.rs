//! Pure boundary conversions from `gary_types` platform DTOs into typed WIT values.

use gary_types::platform::{
    AirPlayTarget, AudioDeviceState, AudioDeviceSummary, AudioScope, AudioSnapshot, AwakeMode,
    BatterySnapshot, BluetoothSnapshot, BrightnessSnapshot, FocusSnapshot, MediaCommand,
    NowPlayingSnapshot, PowerAction, WifiNetwork, WifiSnapshot,
};
use gary_types::{ClockSnapshot, MediaKey, Modifiers, TopicPayload};

use crate::slot::gary::plugin::{
    audio, battery, bluetooth, brightness, clock, events, focus, now_playing, power, wifi,
};

fn classify_transport(raw: &str) -> audio::Transport {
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

fn classify_device_kind(name: &str, transport: audio::Transport, input: bool) -> audio::DeviceKind {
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

pub(crate) const fn audio_scope_from_wit(scope: audio::Scope) -> AudioScope {
    match scope {
        audio::Scope::Output => AudioScope::Output,
        audio::Scope::Input => AudioScope::Input,
    }
}

pub(crate) fn clock_snapshot_to_wit(c: &ClockSnapshot) -> clock::Snapshot {
    clock::Snapshot {
        unix: c.unix,
        hour: c.hour,
        minute: c.minute,
        second: c.second,
        text: c.text.to_string(),
        formatted: c.formatted.to_string(),
    }
}

pub(crate) fn airplay_to_wit(target: &AirPlayTarget) -> audio::AirplayTarget {
    audio::AirplayTarget {
        name: target.name.clone(),
        selected: target.selected,
    }
}

fn device_summary_to_wit(d: &AudioDeviceSummary) -> audio::DeviceSummary {
    let transport = classify_transport(&d.transport);
    let kind = classify_device_kind(&d.name, transport, d.input && !d.output);
    audio::DeviceSummary {
        id: d.id.clone(),
        name: d.name.clone(),
        transport,
        kind,
        output: d.output,
        input: d.input,
    }
}

fn device_state_to_wit(d: &AudioDeviceState, input_only: bool) -> audio::DeviceState {
    let transport = classify_transport(&d.transport);
    let kind = classify_device_kind(&d.name, transport, input_only);
    let level = to_level(d.volume, d.muted);
    audio::DeviceState {
        id: d.id.clone(),
        name: d.name.clone(),
        transport,
        kind,
        level,
    }
}

pub(crate) fn audio_snapshot_to_wit(s: &AudioSnapshot) -> audio::Snapshot {
    audio::Snapshot {
        devices: s.devices.iter().map(device_summary_to_wit).collect(),
        output: s.output.as_ref().map(|d| device_state_to_wit(d, false)),
        input: s.input.as_ref().map(|d| device_state_to_wit(d, true)),
    }
}

pub(crate) fn brightness_snapshot_to_wit(s: &BrightnessSnapshot) -> brightness::Snapshot {
    brightness::Snapshot {
        displays: s
            .displays
            .iter()
            .map(|d| brightness::DisplayLevel {
                id: d.id.clone(),
                builtin: d.builtin,
                brightness: d
                    .brightness
                    .filter(|v| v.is_finite())
                    .map(crate::clamp_unit),
                control: d.control.clone(),
            })
            .collect(),
    }
}

fn bluetooth_permission_to_wit(raw: &str) -> bluetooth::Permission {
    match raw.trim().to_ascii_lowercase().as_str() {
        "allowed" | "authorized" => bluetooth::Permission::Allowed,
        "denied" => bluetooth::Permission::Denied,
        "restricted" => bluetooth::Permission::Restricted,
        _ => bluetooth::Permission::Unknown,
    }
}

pub(crate) fn bluetooth_snapshot_to_wit(s: &BluetoothSnapshot) -> bluetooth::Snapshot {
    let permission = bluetooth_permission_to_wit(&s.permission);
    let radio = if !s.available {
        bluetooth::RadioState::Unavailable
    } else {
        match s.power {
            Some(true) => bluetooth::RadioState::On(bluetooth::PoweredState {
                devices: s
                    .devices
                    .iter()
                    .map(|d| bluetooth::Device {
                        address: d.address.clone(),
                        name: d.name.clone(),
                        connected: d.connected,
                        battery: d.battery,
                    })
                    .collect(),
                nearby: s
                    .nearby
                    .iter()
                    .map(|n| bluetooth::NearbyDevice {
                        address: n.address.clone(),
                        name: n.name.clone(),
                    })
                    .collect(),
            }),
            Some(false) => bluetooth::RadioState::Off,
            None => bluetooth::RadioState::Unavailable,
        }
    };
    bluetooth::Snapshot { radio, permission }
}

pub(crate) fn battery_snapshot_to_wit(s: &BatterySnapshot) -> battery::Snapshot {
    if !s.present {
        return battery::Snapshot::Absent;
    }
    let percent = s.percent.filter(|p| p.is_finite()).map_or(0.0, |p| {
        crate::clamp_unit((p.clamp(0.0, 100.0) / 100.0) as f32)
    });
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

pub(crate) fn focus_snapshot_to_wit(s: &FocusSnapshot) -> focus::Snapshot {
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
    value
        .filter(|x| x.is_finite() && *x >= 0.0)
        .map(|x| if x == 0.0 { 0.0 } else { x })
}

pub(crate) fn now_playing_snapshot_to_wit(s: &NowPlayingSnapshot) -> now_playing::Snapshot {
    let title = s
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())?
        .to_owned();
    Some(now_playing::Track {
        title,
        artist: s.artist.clone(),
        album: s.album.clone(),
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
pub fn wifi_network_to_wit(n: &WifiNetwork) -> wifi::Network {
    wifi::Network {
        ssid: n.ssid.clone().unwrap_or_default(),
        bssid: n.bssid.clone(),
        rssi_dbm: n.rssi,
        noise_dbm: n.noise,
        channel: n.channel,
        secure: n.secure,
        known: n.known,
    }
}

pub(crate) fn wifi_snapshot_to_wit(s: &WifiSnapshot) -> wifi::Snapshot {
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
            ssid: s.ssid.clone(),
            rssi_dbm: s.rssi,
            transmit_rate_mbps: sanitize_non_neg_f64(s.transmit_rate),
        })
    } else {
        wifi::RadioState::Disconnected
    };
    wifi::Snapshot {
        radio,
        location,
        interface_name: s.interface.clone(),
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
        TopicPayload::Clock(c) => Some(events::TopicUpdate::Clock(clock_snapshot_to_wit(c))),
        TopicPayload::Audio(a) => Some(events::TopicUpdate::Audio(audio_snapshot_to_wit(
            a.as_ref(),
        ))),
        TopicPayload::Brightness(b) => Some(events::TopicUpdate::Brightness(
            brightness_snapshot_to_wit(b.as_ref()),
        )),
        TopicPayload::Bluetooth(b) => Some(events::TopicUpdate::Bluetooth(
            bluetooth_snapshot_to_wit(b.as_ref()),
        )),
        TopicPayload::Battery(b) => Some(events::TopicUpdate::Battery(battery_snapshot_to_wit(
            b.as_ref(),
        ))),
        TopicPayload::Focus(f) => Some(events::TopicUpdate::Focus(focus_snapshot_to_wit(
            f.as_ref(),
        ))),
        TopicPayload::NowPlaying(np) => Some(events::TopicUpdate::NowPlaying(
            now_playing_snapshot_to_wit(np.as_ref()),
        )),
        TopicPayload::Wifi(w) => Some(events::TopicUpdate::Wifi(wifi_snapshot_to_wit(w.as_ref()))),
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
    use gary_types::platform::{BluetoothDevice, BluetoothNearbyDevice, BrightnessDisplay};
    use tear_pbt::prelude::*;

    use super::*;

    #[test]
    fn classify_transport_maps_known_and_unknown_variants() {
        let cases = [
            ("Built-In", audio::Transport::BuiltIn),
            ("builtin", audio::Transport::BuiltIn),
            ("  BLUETOOTH ", audio::Transport::Bluetooth),
            ("airplay", audio::Transport::Airplay),
            ("hdmi", audio::Transport::Hdmi),
            ("DisplayPort", audio::Transport::DisplayPort),
            ("display-port", audio::Transport::DisplayPort),
            ("continuity", audio::Transport::Continuity),
            ("USB", audio::Transport::Usb),
            ("aggregate", audio::Transport::Aggregate),
            ("virtual", audio::Transport::VirtualDevice),
            ("virtual-device", audio::Transport::VirtualDevice),
            ("firewire", audio::Transport::Other),
            ("", audio::Transport::Other),
        ];
        for (raw, expected) in cases {
            assert_eq!(classify_transport(raw), expected, "raw={raw:?}");
        }
    }

    #[tear_pbt::test]
    fn classify_device_kind_respects_classification_precedence() {
        let g = gens::tuple((
            gens::constant_from([
                audio::Transport::BuiltIn,
                audio::Transport::Bluetooth,
                audio::Transport::Hdmi,
                audio::Transport::DisplayPort,
                audio::Transport::Usb,
            ]),
            gens::bool(),
        ));
        property(g, |_cx, (transport, input)| {
            prop_assert_eq!(
                classify_device_kind("AirPods Pro", transport, input),
                audio::DeviceKind::Headphones
            );
            prop_assert_eq!(
                classify_device_kind("Sony WH-1000XM5", transport, input),
                audio::DeviceKind::Headphones
            );
            let is_display_bus = matches!(
                transport,
                audio::Transport::Hdmi | audio::Transport::DisplayPort
            );
            let generic_kind = classify_device_kind("Studio Output", transport, input);
            if is_display_bus {
                prop_assert_eq!(generic_kind, audio::DeviceKind::Display);
                prop_assert_eq!(
                    classify_device_kind("MacBook Pro Speakers", transport, input),
                    audio::DeviceKind::Display
                );
            } else if input {
                prop_assert_eq!(generic_kind, audio::DeviceKind::Microphone);
                prop_assert_eq!(
                    classify_device_kind("MacBook Pro Speakers", transport, input),
                    audio::DeviceKind::Microphone
                );
            } else {
                prop_assert_eq!(generic_kind, audio::DeviceKind::Other);
                prop_assert_eq!(
                    classify_device_kind("MacBook Pro Speakers", transport, input),
                    audio::DeviceKind::Speaker
                );
                prop_assert_eq!(
                    classify_device_kind("HomePod mini", transport, input),
                    audio::DeviceKind::Speaker
                );
            }
        })
        .check();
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
                        prop_assert!(
                            out.is_finite()
                                && (0.0..=1.0).contains(&out)
                                && !(out == 0.0 && out.is_sign_negative())
                        );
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
                        prop_assert!(
                            out.is_finite()
                                && (0.0..=1.0).contains(&out)
                                && !(out == 0.0 && out.is_sign_negative())
                        );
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

    #[tear_pbt::test]
    fn brightness_snapshot_sanitizes_and_clamps_unit_range() {
        let g = gens::option(gens::constant_from([
            -5.0_f32,
            -0.0,
            0.0,
            0.35,
            1.0,
            4.2,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ]));
        property(g, |_cx, raw| {
            let snap = BrightnessSnapshot {
                displays: vec![BrightnessDisplay {
                    id: "1".to_owned(),
                    builtin: true,
                    brightness: raw,
                    control: Some("displayservices".to_owned()),
                }],
            };
            let out = brightness_snapshot_to_wit(&snap);
            prop_assert_eq!(out.displays.len(), 1);
            match raw {
                Some(v) if v.is_finite() => {
                    let b = out.displays[0].brightness.expect("finite mapped");
                    prop_assert!(
                        b.is_finite()
                            && (0.0..=1.0).contains(&b)
                            && !(b == 0.0 && b.is_sign_negative())
                    );
                }
                _ => prop_assert_eq!(out.displays[0].brightness, None),
            }
        })
        .check();
    }

    #[tear_pbt::test]
    fn bluetooth_snapshot_maps_typed_radio_and_permission() {
        let g = gens::tuple((
            gens::bool(),
            gens::option(gens::bool()),
            gens::constant_from([
                ("allowed", bluetooth::Permission::Allowed),
                ("Authorized", bluetooth::Permission::Allowed),
                ("denied", bluetooth::Permission::Denied),
                ("restricted", bluetooth::Permission::Restricted),
                ("notDetermined", bluetooth::Permission::Unknown),
                ("unknown", bluetooth::Permission::Unknown),
                ("", bluetooth::Permission::Unknown),
            ]),
        ));
        property(
            g,
            |_cx, (available, power, (permission, expected_permission))| {
                let snap = BluetoothSnapshot {
                    available,
                    permission: permission.to_owned(),
                    power,
                    devices: vec![BluetoothDevice {
                        address: "aa-bb".to_owned(),
                        name: Some("AirPods".to_owned()),
                        connected: true,
                        battery: Some(80),
                    }],
                    nearby: vec![BluetoothNearbyDevice {
                        address: "cc-dd".to_owned(),
                        name: None,
                    }],
                    missing: Vec::new(),
                };
                let out = bluetooth_snapshot_to_wit(&snap);
                prop_assert_eq!(out.permission, expected_permission);
                match (available, power) {
                    (true, Some(true)) => match out.radio {
                        bluetooth::RadioState::On(state) => {
                            prop_assert_eq!(state.devices.len(), 1);
                            prop_assert_eq!(state.nearby.len(), 1);
                        }
                        _ => prop_assert!(false, "expected RadioState::On"),
                    },
                    (true, Some(false)) => {
                        prop_assert!(matches!(out.radio, bluetooth::RadioState::Off));
                    }
                    _ => {
                        prop_assert!(matches!(out.radio, bluetooth::RadioState::Unavailable));
                    }
                }
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn battery_percent_normalizes_to_unit_range_and_zeros_non_finite() {
        let g = gens::tuple((
            gens::bool(),
            gens::option(gens::constant_from([
                -50.0_f64,
                -0.0,
                0.0,
                42.5,
                100.0,
                150.0,
                1e308,
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY,
            ])),
            gens::constant_from(["ac", "battery", "batt", "ups", "unknown"]),
        ));
        property(g, |_cx, (present, percent, source)| {
            let out = battery_snapshot_to_wit(&BatterySnapshot {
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
                            cell.percent.is_finite()
                                && (0.0..=1.0).contains(&cell.percent)
                                && !(cell.percent == 0.0 && cell.percent.is_sign_negative())
                        );
                        if percent.is_none_or(|p| !p.is_finite()) {
                            prop_assert_eq!(cell.percent, 0.0);
                        } else if let Some(p) = percent {
                            let expected = (p.clamp(0.0, 100.0) / 100.0) as f32;
                            prop_assert!((cell.percent - expected).abs() < 1e-6);
                        }
                    }
                    battery::Snapshot::Absent => prop_assert!(false, "expected Present"),
                }
            }
        })
        .check();
    }

    #[tear_pbt::test]
    fn focus_and_wifi_snapshots_map_all_states_cleanly() {
        let g = gens::tuple((
            gens::bool(),
            gens::bool(),
            gens::option(gens::constant_from(["", "  ", "Work"])),
            gens::option(gens::constant_from(["", "dnd"])),
            gens::option(gens::bool()),
            gens::constant_from([
                "allowed",
                "authorizedAlways",
                "denied",
                "restricted",
                "other",
            ]),
        ));
        property(
            g,
            |_cx, (available, active, name, mode, power, location)| {
                let focus_out = focus_snapshot_to_wit(&FocusSnapshot {
                    available,
                    active,
                    mode: mode.map(str::to_owned),
                    name: name.map(str::to_owned),
                });
                match (available, active) {
                    (false, _) => prop_assert!(matches!(focus_out, focus::Snapshot::Unavailable)),
                    (true, false) => prop_assert!(matches!(
                        focus_out,
                        focus::Snapshot::Available(focus::Mode::Inactive)
                    )),
                    (true, true) => match focus_out {
                        focus::Snapshot::Available(focus::Mode::Active(label)) => {
                            prop_assert!(!label.trim().is_empty());
                        }
                        _ => prop_assert!(false, "expected active focus"),
                    },
                }

                let wifi_out = wifi_snapshot_to_wit(&WifiSnapshot {
                    available,
                    powered: active,
                    power,
                    connected: active,
                    ssid: name.map(str::to_owned),
                    location: location.to_owned(),
                    transmit_rate: Some(-1.0),
                    ..WifiSnapshot::default()
                });
                if !available {
                    prop_assert!(matches!(wifi_out.radio, wifi::RadioState::Unavailable));
                } else if !power.unwrap_or(active) {
                    prop_assert!(matches!(wifi_out.radio, wifi::RadioState::Off));
                } else if active || name.is_some_and(|s| !s.trim().is_empty()) {
                    match wifi_out.radio {
                        wifi::RadioState::Connected(conn) => {
                            prop_assert_eq!(conn.transmit_rate_mbps, None);
                        }
                        _ => prop_assert!(false, "expected Connected"),
                    }
                } else {
                    prop_assert!(matches!(wifi_out.radio, wifi::RadioState::Disconnected));
                }
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn media_key_and_awake_mode_roundtrip_and_modifier_mapping() {
        let g = gens::tuple((
            gens::constant_from([
                MediaKey::VolumeUp,
                MediaKey::VolumeDown,
                MediaKey::Mute,
                MediaKey::BrightnessUp,
                MediaKey::BrightnessDown,
                MediaKey::Play,
                MediaKey::Next,
                MediaKey::Previous,
                MediaKey::IlluminationUp,
                MediaKey::IlluminationDown,
            ]),
            gens::bool(),
            gens::u8_range(0..=15),
            gens::constant_from([AwakeMode::Off, AwakeMode::System, AwakeMode::Display]),
        ));
        property(g, |_cx, (key, down, mask, awake)| {
            prop_assert_eq!(awake_mode_from_wit(awake_mode_to_wit(awake)), awake);

            let mut mods = Modifiers::NONE;
            if mask & 1 != 0 {
                mods = mods.union(Modifiers::SHIFT);
            }
            if mask & 2 != 0 {
                mods = mods.union(Modifiers::CTRL);
            }
            if mask & 4 != 0 {
                mods = mods.union(Modifiers::ALT);
            }
            if mask & 8 != 0 {
                mods = mods.union(Modifiers::CMD);
            }
            let mapped = media_key_event_from_gary(key, down, mods);
            let supported = matches!(
                key,
                MediaKey::VolumeUp
                    | MediaKey::VolumeDown
                    | MediaKey::Mute
                    | MediaKey::BrightnessUp
                    | MediaKey::BrightnessDown
            );
            prop_assert_eq!(mapped.is_some(), supported);
            if let Some(ev) = mapped {
                prop_assert_eq!(ev.down, down);
                prop_assert_eq!(
                    ev.modifiers.contains(events::Modifiers::SHIFT),
                    mask & 1 != 0
                );
                prop_assert_eq!(
                    ev.modifiers.contains(events::Modifiers::CONTROL),
                    mask & 2 != 0
                );
                prop_assert_eq!(
                    ev.modifiers.contains(events::Modifiers::OPTION),
                    mask & 4 != 0
                );
                prop_assert_eq!(
                    ev.modifiers.contains(events::Modifiers::COMMAND),
                    mask & 8 != 0
                );
            }
        })
        .check();
    }

    #[tear_pbt::test]
    fn now_playing_and_wifi_sanitize_non_finite_values() {
        let g = gens::option(gens::constant_from([
            -5.0_f64,
            -0.0,
            0.0,
            12.5,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ]));
        property(g, |_cx, val| {
            let np = now_playing_snapshot_to_wit(&NowPlayingSnapshot {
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

            let wf = wifi_snapshot_to_wit(&WifiSnapshot {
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
    fn converts_topic_payloads_and_empty_titles() {
        let clock = TopicPayload::Clock(ClockSnapshot {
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

        let empty_np = TopicPayload::NowPlaying(std::sync::Arc::new(NowPlayingSnapshot {
            title: Some("   ".to_owned()),
            ..NowPlayingSnapshot::default()
        }));
        assert!(matches!(
            topic_update_from_payload(&empty_np),
            Some(events::TopicUpdate::NowPlaying(None))
        ));
    }
}
