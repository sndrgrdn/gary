use std::collections::BTreeSet;

use gary_types::CapabilityName;
use gary_wasm::wit::{audio, events};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginTarget {
    Audio,
    Osd,
    Clock,
}

impl PluginTarget {
    pub const ALL: [Self; 3] = [Self::Audio, Self::Osd, Self::Clock];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Osd => "osd",
            Self::Clock => "clock",
        }
    }

    pub const fn holder_id(self, granted: bool) -> &'static str {
        match (self, granted) {
            (Self::Audio, true) => "tear.audio.granted",
            (Self::Audio, false) => "tear.audio.denied",
            (Self::Osd, true) => "tear.osd.granted",
            (Self::Osd, false) => "tear.osd.denied",
            (Self::Clock, true) => "tear.clock.granted",
            (Self::Clock, false) => "tear.clock.denied",
        }
    }

    pub fn granted_caps(self) -> BTreeSet<CapabilityName> {
        let mut caps = BTreeSet::new();
        match self {
            Self::Audio => {
                caps.insert(CapabilityName::Audio);
                caps.insert(CapabilityName::Screen);
            }
            Self::Osd => {
                caps.insert(CapabilityName::Audio);
                caps.insert(CapabilityName::Brightness);
                caps.insert(CapabilityName::Screen);
            }
            Self::Clock => {
                caps.insert(CapabilityName::Audio);
                caps.insert(CapabilityName::Brightness);
                caps.insert(CapabilityName::Bluetooth);
            }
        }
        caps
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FloatSample {
    Zero,
    Quarter,
    Half,
    One,
    NegOver,
    PosOver,
    Nan,
    PosInf,
    NegInf,
    Huge,
}

impl FloatSample {
    pub const fn value(self) -> f32 {
        match self {
            Self::Zero => 0.0,
            Self::Quarter => 0.25,
            Self::Half => 0.5,
            Self::One => 1.0,
            Self::NegOver => -1.5,
            Self::PosOver => 2.5,
            Self::Nan => f32::NAN,
            Self::PosInf => f32::INFINITY,
            Self::NegInf => f32::NEG_INFINITY,
            Self::Huge => f32::MAX,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKeyKind {
    VolumeUp,
    VolumeDown,
    Mute,
    BrightnessUp,
    BrightnessDown,
}

impl MediaKeyKind {
    pub const fn to_wit(self) -> events::MediaKey {
        match self {
            Self::VolumeUp => events::MediaKey::VolumeUp,
            Self::VolumeDown => events::MediaKey::VolumeDown,
            Self::Mute => events::MediaKey::Mute,
            Self::BrightnessUp => events::MediaKey::BrightnessUp,
            Self::BrightnessDown => events::MediaKey::BrightnessDown,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum SlotOp {
    TopicClock {
        unix: i64,
        hour: i64,
        minute: i64,
        second: i64,
        formatted: String,
    },
    TopicAudio {
        volume: FloatSample,
        has_level: bool,
        muted: bool,
        has_output: bool,
        has_input: bool,
        transport: String,
    },
    TopicBrightness {
        level: FloatSample,
        has_value: bool,
        builtin: bool,
        display_id: String,
    },
    TopicBluetooth {
        available: bool,
        power: Option<bool>,
        battery: Option<u8>,
    },
    MediaKey {
        key: MediaKeyKind,
        down: bool,
        shift: bool,
        control: bool,
        option: bool,
        command: bool,
    },
    Surface {
        opened: bool,
        name: String,
    },
    UiPress {
        use_known: bool,
        action: u32,
    },
    UiMiddlePress {
        use_known: bool,
        action: u32,
    },
    UiScroll {
        use_known: bool,
        action: u32,
        dy: FloatSample,
    },
    UiToggle {
        use_known: bool,
        action: u32,
        checked: bool,
    },
    UiChange {
        use_known: bool,
        action: u32,
        value: FloatSample,
    },
    Timer {
        use_scheduled: bool,
        token: u64,
    },
    Render {
        surface: String,
    },
    DrainCommands,
    DrainLogs,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WasmSlotAction {
    pub plugin: PluginTarget,
    pub granted: bool,
    pub op: SlotOp,
}

pub fn build_audio_snapshot(
    volume: FloatSample,
    has_level: bool,
    muted: bool,
    has_output: bool,
    has_input: bool,
    transport_raw: &str,
) -> audio::Snapshot {
    let transport = match transport_raw {
        "bluetooth" => audio::Transport::Bluetooth,
        "airplay" => audio::Transport::Airplay,
        "usb" => audio::Transport::Usb,
        _ => audio::Transport::BuiltIn,
    };
    let level = if !has_level {
        audio::Level::Unavailable
    } else if muted {
        audio::Level::Muted(volume.value())
    } else {
        audio::Level::Active(volume.value())
    };
    let output = has_output.then(|| audio::DeviceState {
        id: "builtin-out".to_owned(),
        name: "MacBook Pro Speakers".to_owned(),
        transport,
        kind: audio::DeviceKind::Speaker,
        level,
    });
    let input = has_input.then(|| audio::DeviceState {
        id: "builtin-in".to_owned(),
        name: "MacBook Pro Microphone".to_owned(),
        transport: audio::Transport::BuiltIn,
        kind: audio::DeviceKind::Microphone,
        level,
    });
    audio::Snapshot {
        devices: vec![audio::DeviceSummary {
            id: "builtin-out".to_owned(),
            name: "MacBook Pro Speakers".to_owned(),
            transport,
            kind: audio::DeviceKind::Speaker,
            output: true,
            input: has_input,
        }],
        output,
        input,
    }
}

fn clock(unix: i64, hour: i64, minute: i64, second: i64, formatted: &str) -> SlotOp {
    SlotOp::TopicClock {
        unix,
        hour,
        minute,
        second,
        formatted: formatted.to_owned(),
    }
}

fn audio_op(
    volume: FloatSample,
    has_level: bool,
    muted: bool,
    has_output: bool,
    has_input: bool,
    transport: &str,
) -> SlotOp {
    SlotOp::TopicAudio {
        volume,
        has_level,
        muted,
        has_output,
        has_input,
        transport: transport.to_owned(),
    }
}

fn bright_op(level: FloatSample, has_value: bool, builtin: bool, display_id: &str) -> SlotOp {
    SlotOp::TopicBrightness {
        level,
        has_value,
        builtin,
        display_id: display_id.to_owned(),
    }
}

fn key_op(key: MediaKeyKind, down: bool, shift: bool, option: bool, ctrl_cmd: bool) -> SlotOp {
    SlotOp::MediaKey {
        key,
        down,
        shift,
        control: ctrl_cmd,
        option,
        command: ctrl_cmd,
    }
}

fn surface_op(opened: bool, name: &str) -> SlotOp {
    SlotOp::Surface {
        opened,
        name: name.to_owned(),
    }
}

fn render_op(surface: &str) -> SlotOp {
    SlotOp::Render {
        surface: surface.to_owned(),
    }
}

pub fn op_choices() -> Vec<(u32, SlotOp)> {
    vec![
        (2, clock(1_700_000_123, 9, 43, 3, "09:43")),
        (2, clock(-86_401, 23, 59, 59, "23:59:59")),
        (
            3,
            audio_op(FloatSample::Quarter, true, false, true, true, "built-in"),
        ),
        (
            2,
            audio_op(FloatSample::Nan, true, false, true, false, "bluetooth"),
        ),
        (
            2,
            audio_op(FloatSample::PosInf, true, true, true, false, "airplay"),
        ),
        (
            2,
            audio_op(FloatSample::NegOver, false, false, false, false, "usb"),
        ),
        (
            2,
            bright_op(FloatSample::Half, true, true, "builtin-display"),
        ),
        (
            2,
            bright_op(FloatSample::Nan, true, true, "builtin-display"),
        ),
        (2, bright_op(FloatSample::PosOver, true, false, "ext-1")),
        (
            1,
            SlotOp::TopicBluetooth {
                available: true,
                power: Some(true),
                battery: Some(85),
            },
        ),
        (
            1,
            SlotOp::TopicBluetooth {
                available: false,
                power: None,
                battery: None,
            },
        ),
        (3, key_op(MediaKeyKind::VolumeUp, true, false, false, false)),
        (2, key_op(MediaKeyKind::VolumeDown, true, true, true, false)),
        (2, key_op(MediaKeyKind::Mute, true, false, false, true)),
        (
            2,
            key_op(MediaKeyKind::BrightnessUp, true, false, false, false),
        ),
        (
            2,
            key_op(MediaKeyKind::BrightnessDown, false, true, true, false),
        ),
        (2, surface_op(true, "main")),
        (2, surface_op(false, "main")),
        (1, surface_op(true, "osd")),
        (1, surface_op(false, "unknown")),
        (
            2,
            SlotOp::UiPress {
                use_known: true,
                action: 0,
            },
        ),
        (
            1,
            SlotOp::UiPress {
                use_known: false,
                action: u32::MAX,
            },
        ),
        (
            2,
            SlotOp::UiMiddlePress {
                use_known: true,
                action: 0,
            },
        ),
        (
            1,
            SlotOp::UiMiddlePress {
                use_known: false,
                action: 9999,
            },
        ),
        (
            2,
            SlotOp::UiScroll {
                use_known: true,
                action: 0,
                dy: FloatSample::One,
            },
        ),
        (
            2,
            SlotOp::UiScroll {
                use_known: true,
                action: 1,
                dy: FloatSample::Nan,
            },
        ),
        (
            1,
            SlotOp::UiScroll {
                use_known: false,
                action: 42,
                dy: FloatSample::NegInf,
            },
        ),
        (
            1,
            SlotOp::UiToggle {
                use_known: true,
                action: 0,
                checked: true,
            },
        ),
        (
            1,
            SlotOp::UiToggle {
                use_known: false,
                action: 777,
                checked: false,
            },
        ),
        (
            2,
            SlotOp::UiChange {
                use_known: true,
                action: 0,
                value: FloatSample::Half,
            },
        ),
        (
            2,
            SlotOp::UiChange {
                use_known: true,
                action: 0,
                value: FloatSample::Nan,
            },
        ),
        (
            2,
            SlotOp::UiChange {
                use_known: true,
                action: 0,
                value: FloatSample::NegOver,
            },
        ),
        (
            1,
            SlotOp::UiChange {
                use_known: false,
                action: u32::MAX,
                value: FloatSample::Huge,
            },
        ),
        (
            2,
            SlotOp::Timer {
                use_scheduled: true,
                token: 0,
            },
        ),
        (
            1,
            SlotOp::Timer {
                use_scheduled: false,
                token: 0,
            },
        ),
        (
            1,
            SlotOp::Timer {
                use_scheduled: false,
                token: 999,
            },
        ),
        (
            1,
            SlotOp::Timer {
                use_scheduled: false,
                token: u64::MAX,
            },
        ),
        (3, render_op("bar")),
        (3, render_op("main")),
        (3, render_op("osd")),
        (1, render_op("unknown")),
        (2, SlotOp::DrainCommands),
        (2, SlotOp::DrainLogs),
    ]
}
