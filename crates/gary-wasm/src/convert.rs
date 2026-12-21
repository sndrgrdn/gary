//! Pure boundary conversions from `gary_types` platform DTOs into typed WIT values.

use gary_types::platform::{
    AirPlayTarget, AudioDeviceState, AudioDeviceSummary, AudioScope, AudioSnapshot,
    BluetoothSnapshot, BrightnessSnapshot,
};
use gary_types::{MediaKey, Modifiers, TopicPayload};

use crate::slot::gary::plugin::{audio, bluetooth, brightness, clock, events};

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
    let clamped = if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    };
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
        TopicPayload::Apps(_)
        | TopicPayload::Battery(_)
        | TopicPayload::Calendar(_)
        | TopicPayload::Clipboard(_)
        | TopicPayload::Dock(_)
        | TopicPayload::Focus(_)
        | TopicPayload::NotificationsEmpty
        | TopicPayload::NowPlaying(_)
        | TopicPayload::Screen(_)
        | TopicPayload::Session(_)
        | TopicPayload::System(_)
        | TopicPayload::Tray(_)
        | TopicPayload::Wifi(_)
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

    #[tear_pbt::test]
    fn classify_transport_and_kind_are_total() {
        let g = gens::tuple((gens::string(), gens::string(), gens::bool()));
        property(g, |_cx, (transport_raw, name, input)| {
            let tr = classify_transport(&transport_raw);
            let _ = classify_device_kind(&name, tr, input);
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
}
