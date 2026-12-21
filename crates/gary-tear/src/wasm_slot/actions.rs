use std::collections::BTreeSet;

use gary_types::{CapabilityName, Topic, TopicCapability};
use serde::{Deserialize, Serialize};

use super::topics::{
    AirplayResultKind, AudioTransportKind, AwakeModeKind, BatteryKind, BluetoothRadioKind,
    DragPhaseKind, FloatSample, FocusKind, MediaKeyKind, NowPlayingKind, WifiRadioKind,
    WifiScanResultKind,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotProfile {
    DeniedAll,
    AudioBrightness,
    NetBtPower,
    FullCaps,
}

impl SlotProfile {
    pub const ALL: [Self; 4] = [
        Self::DeniedAll,
        Self::AudioBrightness,
        Self::NetBtPower,
        Self::FullCaps,
    ];

    pub const fn holder_id(self) -> &'static str {
        match self {
            Self::DeniedAll => "tear.probe.denied_all",
            Self::AudioBrightness => "tear.probe.audio_brightness",
            Self::NetBtPower => "tear.probe.net_bt_power",
            Self::FullCaps => "tear.probe.full_caps",
        }
    }

    pub fn allowed_uses(self) -> BTreeSet<CapabilityName> {
        let caps: &[CapabilityName] = match self {
            Self::DeniedAll => &[],
            Self::AudioBrightness => &[
                CapabilityName::Audio,
                CapabilityName::Brightness,
                CapabilityName::NowPlaying,
            ],
            Self::NetBtPower => &[
                CapabilityName::Bluetooth,
                CapabilityName::WiFi,
                CapabilityName::Power,
            ],
            Self::FullCaps => &[
                CapabilityName::Audio,
                CapabilityName::Brightness,
                CapabilityName::Bluetooth,
                CapabilityName::NowPlaying,
                CapabilityName::WiFi,
                CapabilityName::Power,
            ],
        };
        caps.iter().copied().collect()
    }

    pub fn subscribed_topics(self) -> BTreeSet<Topic> {
        let caps: &[CapabilityName] = match self {
            Self::DeniedAll | Self::FullCaps => &[
                CapabilityName::Clock,
                CapabilityName::Audio,
                CapabilityName::Brightness,
                CapabilityName::Bluetooth,
                CapabilityName::NowPlaying,
                CapabilityName::WiFi,
                CapabilityName::Battery,
                CapabilityName::Focus,
            ],
            Self::AudioBrightness => &[
                CapabilityName::Clock,
                CapabilityName::Audio,
                CapabilityName::Brightness,
                CapabilityName::NowPlaying,
            ],
            Self::NetBtPower => &[
                CapabilityName::Clock,
                CapabilityName::Bluetooth,
                CapabilityName::WiFi,
                CapabilityName::Battery,
                CapabilityName::Focus,
            ],
        };
        caps.iter()
            .filter_map(|&cap| TopicCapability::new(cap).ok().map(Topic::Capability))
            .collect()
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReloadKind {
    Valid,
    EmptyBytes,
    GarbageBytes,
    TruncatedWasm,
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
        transport: AudioTransportKind,
        blank_names: bool,
    },
    TopicAirplayTargets {
        kind: AirplayResultKind,
    },
    TopicBrightness {
        level: FloatSample,
        has_value: bool,
        builtin: bool,
        display_id: String,
    },
    TopicBluetooth {
        kind: BluetoothRadioKind,
    },
    TopicBattery {
        kind: BatteryKind,
    },
    TopicFocus {
        kind: FocusKind,
    },
    TopicNowPlaying {
        kind: NowPlayingKind,
    },
    TopicWifi {
        kind: WifiRadioKind,
    },
    TopicWifiScan {
        kind: WifiScanResultKind,
    },
    TopicPowerAwake {
        mode: AwakeModeKind,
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
        phase: DragPhaseKind,
    },
    UiSelect {
        use_known: bool,
        action: u32,
        index: u32,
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
    Reload {
        kind: ReloadKind,
    },
    TriggerTrap,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WasmSlotAction {
    pub profile: SlotProfile,
    pub op: SlotOp,
}

fn clock_op(unix: i64, hour: i64, minute: i64, second: i64, formatted: &str) -> SlotOp {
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
    transport: AudioTransportKind,
    blank_names: bool,
) -> SlotOp {
    SlotOp::TopicAudio {
        volume,
        has_level,
        muted,
        has_output,
        has_input,
        transport,
        blank_names,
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

fn press_op(use_known: bool, action: u32) -> SlotOp {
    SlotOp::UiPress { use_known, action }
}

fn scroll_op(use_known: bool, action: u32, dy: FloatSample) -> SlotOp {
    SlotOp::UiScroll {
        use_known,
        action,
        dy,
    }
}

fn toggle_op(use_known: bool, action: u32, checked: bool) -> SlotOp {
    SlotOp::UiToggle {
        use_known,
        action,
        checked,
    }
}

fn change_op(use_known: bool, action: u32, value: FloatSample, phase: DragPhaseKind) -> SlotOp {
    SlotOp::UiChange {
        use_known,
        action,
        value,
        phase,
    }
}

fn select_op(use_known: bool, action: u32, index: u32) -> SlotOp {
    SlotOp::UiSelect {
        use_known,
        action,
        index,
    }
}

fn timer_op(use_scheduled: bool, token: u64) -> SlotOp {
    SlotOp::Timer {
        use_scheduled,
        token,
    }
}

pub fn op_choices() -> Vec<(u32, SlotOp)> {
    use AirplayResultKind as Ap;
    use AudioTransportKind as At;
    use AwakeModeKind as Aw;
    use BatteryKind as Bat;
    use BluetoothRadioKind as Bt;
    use DragPhaseKind as Dp;
    use FloatSample as F;
    use FocusKind as Foc;
    use MediaKeyKind as Mk;
    use NowPlayingKind as Np;
    use ReloadKind as Rl;
    use WifiRadioKind as Wi;
    use WifiScanResultKind as Ws;

    vec![
        (2, clock_op(1_700_000_123, 9, 43, 3, "09:43")),
        (1, clock_op(-86_401, 23, 59, 59, "")),
        (
            2,
            audio_op(F::Quarter, true, false, true, true, At::BuiltIn, false),
        ),
        (
            2,
            audio_op(F::Nan, true, false, true, false, At::Bluetooth, true),
        ),
        (
            1,
            audio_op(F::PosInf, true, true, true, false, At::Airplay, false),
        ),
        (
            1,
            audio_op(F::NegOver, false, false, false, false, At::Usb, true),
        ),
        (
            2,
            SlotOp::TopicAirplayTargets {
                kind: Ap::Populated,
            },
        ),
        (
            1,
            SlotOp::TopicAirplayTargets {
                kind: Ap::BlankName,
            },
        ),
        (1, SlotOp::TopicAirplayTargets { kind: Ap::ErrMsg }),
        (2, bright_op(F::Half, true, true, "builtin-display")),
        (1, bright_op(F::Nan, true, true, "")),
        (1, bright_op(F::PosOver, true, false, "ext-1")),
        (2, SlotOp::TopicBluetooth { kind: Bt::OnNormal }),
        (
            1,
            SlotOp::TopicBluetooth {
                kind: Bt::OnHostile,
            },
        ),
        (1, SlotOp::TopicBluetooth { kind: Bt::Off }),
        (
            1,
            SlotOp::TopicBluetooth {
                kind: Bt::Unavailable,
            },
        ),
        (
            2,
            SlotOp::TopicBattery {
                kind: Bat::OnBattery,
            },
        ),
        (
            1,
            SlotOp::TopicBattery {
                kind: Bat::OverHundred,
            },
        ),
        (1, SlotOp::TopicBattery { kind: Bat::Nan }),
        (
            1,
            SlotOp::TopicBattery {
                kind: Bat::Negative,
            },
        ),
        (1, SlotOp::TopicBattery { kind: Bat::Absent }),
        (
            2,
            SlotOp::TopicFocus {
                kind: Foc::ActiveWork,
            },
        ),
        (
            1,
            SlotOp::TopicFocus {
                kind: Foc::ActiveBlank,
            },
        ),
        (
            1,
            SlotOp::TopicFocus {
                kind: Foc::Inactive,
            },
        ),
        (
            1,
            SlotOp::TopicFocus {
                kind: Foc::Unavailable,
            },
        ),
        (2, SlotOp::TopicNowPlaying { kind: Np::Playing }),
        (1, SlotOp::TopicNowPlaying { kind: Np::Hostile }),
        (1, SlotOp::TopicNowPlaying { kind: Np::None }),
        (
            2,
            SlotOp::TopicWifi {
                kind: Wi::ConnectedNormal,
            },
        ),
        (
            1,
            SlotOp::TopicWifi {
                kind: Wi::ConnectedHostile,
            },
        ),
        (
            1,
            SlotOp::TopicWifi {
                kind: Wi::Disconnected,
            },
        ),
        (
            1,
            SlotOp::TopicWifi {
                kind: Wi::Unavailable,
            },
        ),
        (
            2,
            SlotOp::TopicWifiScan {
                kind: Ws::Populated,
            },
        ),
        (
            1,
            SlotOp::TopicWifiScan {
                kind: Ws::BlankSsid,
            },
        ),
        (1, SlotOp::TopicWifiScan { kind: Ws::ErrMsg }),
        (2, SlotOp::TopicPowerAwake { mode: Aw::System }),
        (1, SlotOp::TopicPowerAwake { mode: Aw::Display }),
        (1, SlotOp::TopicPowerAwake { mode: Aw::Off }),
        (3, key_op(Mk::VolumeUp, true, false, false, false)),
        (2, key_op(Mk::VolumeDown, true, true, true, false)),
        (2, key_op(Mk::Mute, true, false, false, true)),
        (2, key_op(Mk::BrightnessUp, true, false, false, false)),
        (1, key_op(Mk::BrightnessDown, false, true, true, false)),
        (4, surface_op(true, "main")),
        (2, surface_op(false, "main")),
        (2, surface_op(true, "osd")),
        (2, surface_op(false, "osd")),
        (1, surface_op(false, "unknown")),
        (6, render_op("main")),
        (5, render_op("bar")),
        (4, render_op("osd")),
        (1, render_op("unknown")),
        (3, press_op(true, 0)),
        (3, press_op(true, 1)),
        (3, press_op(true, 2)),
        (3, press_op(true, 5)),
        (1, press_op(false, u32::MAX)),
        (
            3,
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
        (3, scroll_op(true, 0, F::One)),
        (2, scroll_op(true, 1, F::NegOver)),
        (1, scroll_op(true, 0, F::Nan)),
        (1, scroll_op(false, 42, F::NegInf)),
        (3, toggle_op(true, 0, true)),
        (3, toggle_op(true, 1, false)),
        (1, toggle_op(false, 777, false)),
        (3, change_op(true, 0, F::Quarter, Dp::Start)),
        (3, change_op(true, 1, F::Half, Dp::Move)),
        (3, change_op(true, 0, F::One, Dp::Commit)),
        (2, change_op(true, 1, F::Nan, Dp::Cancel)),
        (2, change_op(true, 0, F::NegOver, Dp::Commit)),
        (1, change_op(false, u32::MAX, F::Huge, Dp::Move)),
        (3, select_op(true, 0, 1)),
        (2, select_op(true, 0, 2)),
        (2, select_op(true, 0, 0)),
        (2, select_op(true, 0, 3)),
        (1, select_op(true, 0, u32::MAX)),
        (1, select_op(false, u32::MAX, 0)),
        (6, SlotOp::DrainCommands),
        (6, timer_op(true, 0)),
        (1, timer_op(false, 0)),
        (1, timer_op(false, u64::MAX)),
        (3, SlotOp::DrainLogs),
        (2, SlotOp::Reload { kind: Rl::Valid }),
        (
            1,
            SlotOp::Reload {
                kind: Rl::EmptyBytes,
            },
        ),
        (
            1,
            SlotOp::Reload {
                kind: Rl::GarbageBytes,
            },
        ),
        (
            1,
            SlotOp::Reload {
                kind: Rl::TruncatedWasm,
            },
        ),
        (1, SlotOp::TriggerTrap),
    ]
}
