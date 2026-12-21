use gary_types::{AwakeMode, MediaKey};
use gary_wasm::wit::ui;
use serde::{Deserialize, Serialize};
use tear_host::Choice;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManifestProfile {
    Full,
    Reduced,
}

impl ManifestProfile {
    pub const fn manifest_json(self) -> &'static str {
        match self {
            Self::Full => {
                r#"{
                    "schemaVersion": 2,
                    "id": "user.probe",
                    "name": "Probe Wasm",
                    "kinds": ["bar-widget", "menu", "overlay"],
                    "entryPoints": {
                        "bar-widget": "probe.wasm",
                        "menu": "probe.wasm",
                        "overlay": "probe.wasm"
                    },
                    "surfaces": {
                        "menu": ["main"],
                        "overlay": ["osd"]
                    },
                    "uses": ["audio", "brightness", "bluetooth", "wifi", "power", "nowplaying"],
                    "subscribes": ["clock", "audio", "brightness", "bluetooth", "wifi", "battery", "focus", "nowplaying"],
                    "mediakeys": ["volume-up", "volume-down", "mute", "brightness-up", "brightness-down"],
                    "keepLoaded": ["menu", "overlay"]
                }"#
            }
            Self::Reduced => {
                r#"{
                    "schemaVersion": 2,
                    "id": "user.probe",
                    "name": "Probe Wasm",
                    "kinds": ["bar-widget", "menu", "overlay"],
                    "entryPoints": {
                        "bar-widget": "probe.wasm",
                        "menu": "probe.wasm",
                        "overlay": "probe.wasm"
                    },
                    "surfaces": {
                        "menu": ["main"],
                        "overlay": ["osd"]
                    },
                    "uses": ["audio", "brightness"],
                    "subscribes": ["clock", "audio", "brightness"],
                    "mediakeys": ["volume-up", "volume-down", "mute", "brightness-up", "brightness-down"],
                    "keepLoaded": ["menu", "overlay"]
                }"#
            }
        }
    }

    pub const fn has_power(self) -> bool {
        matches!(self, Self::Full)
    }

    pub const fn opposite(self) -> Self {
        match self {
            Self::Full => Self::Reduced,
            Self::Reduced => Self::Full,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKeyChoice {
    VolumeUp,
    VolumeDown,
    Mute,
    BrightnessUp,
    BrightnessDown,
}

impl MediaKeyChoice {
    pub const fn to_gary(self) -> MediaKey {
        match self {
            Self::VolumeUp => MediaKey::VolumeUp,
            Self::VolumeDown => MediaKey::VolumeDown,
            Self::Mute => MediaKey::Mute,
            Self::BrightnessUp => MediaKey::BrightnessUp,
            Self::BrightnessDown => MediaKey::BrightnessDown,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DragPhaseChoice {
    Start,
    Move,
    Commit,
    Cancel,
}

impl DragPhaseChoice {
    pub const fn to_wit(self) -> ui::DragPhase {
        match self {
            Self::Start => ui::DragPhase::Start,
            Self::Move => ui::DragPhase::Move,
            Self::Commit => ui::DragPhase::Commit,
            Self::Cancel => ui::DragPhase::Cancel,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AwakeChoice {
    Off,
    System,
    Display,
}

impl AwakeChoice {
    pub const fn index(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::System => 1,
            Self::Display => 2,
        }
    }

    pub const fn mode(self) -> AwakeMode {
        match self {
            Self::Off => AwakeMode::Off,
            Self::System => AwakeMode::System,
            Self::Display => AwakeMode::Display,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum WasmDriverAction {
    UiBarPress,
    UiBarMiddlePress,
    UiBarScroll {
        dy: i32,
    },
    UiMainToggleRadio {
        checked: bool,
    },
    UiMainDragSlider {
        brightness: bool,
        pct: u8,
        phase: DragPhaseChoice,
    },
    UiMainSelectAwake {
        mode: AwakeChoice,
    },
    UiMainPress {
        hide_all: bool,
    },
    MediaKey {
        key: MediaKeyChoice,
        fine: bool,
    },
    AdvanceAndFireTimers {
        dt_ms: u64,
    },
    CancelOsdByClose,
    WriteWasm {
        valid: bool,
    },
    ReloadPlugins,
    SwitchManifestProfile {
        profile: ManifestProfile,
    },
    ToggleEnabled {
        enabled: bool,
    },
    ExhaustRestartBudget,
    ApplyTheme {
        bg: String,
    },
    IpcTree {
        target: String,
    },
    IpcClick {
        target: String,
        key: String,
    },
    IpcScroll {
        dy: i32,
    },
    IpcAction {
        name: String,
    },
    TickFeeds {
        dt_ms: u64,
    },
}

pub fn driver_choices() -> Vec<Choice<WasmDriverAction>> {
    use WasmDriverAction as A;
    vec![
        Choice::exact(A::UiBarPress).weight(2),
        Choice::exact(A::UiBarMiddlePress).weight(2),
        Choice::exact(A::UiBarScroll { dy: 12 }).weight(2),
        Choice::exact(A::UiBarScroll { dy: -12 }),
        Choice::exact(A::UiMainToggleRadio { checked: true }).weight(2),
        Choice::exact(A::UiMainToggleRadio { checked: false }),
        Choice::exact(A::UiMainDragSlider {
            brightness: false,
            pct: 30,
            phase: DragPhaseChoice::Start,
        })
        .weight(2),
        Choice::exact(A::UiMainDragSlider {
            brightness: false,
            pct: 65,
            phase: DragPhaseChoice::Move,
        }),
        Choice::exact(A::UiMainDragSlider {
            brightness: false,
            pct: 80,
            phase: DragPhaseChoice::Commit,
        })
        .weight(2),
        Choice::exact(A::UiMainDragSlider {
            brightness: true,
            pct: 50,
            phase: DragPhaseChoice::Cancel,
        }),
        Choice::exact(A::UiMainSelectAwake {
            mode: AwakeChoice::Display,
        })
        .weight(3),
        Choice::exact(A::UiMainSelectAwake {
            mode: AwakeChoice::System,
        })
        .weight(2),
        Choice::exact(A::UiMainSelectAwake {
            mode: AwakeChoice::Off,
        })
        .weight(2),
        Choice::exact(A::UiMainPress { hide_all: false }),
        Choice::exact(A::UiMainPress { hide_all: true }),
        Choice::exact(A::MediaKey {
            key: MediaKeyChoice::VolumeUp,
            fine: false,
        })
        .weight(3),
        Choice::exact(A::MediaKey {
            key: MediaKeyChoice::VolumeDown,
            fine: true,
        }),
        Choice::exact(A::MediaKey {
            key: MediaKeyChoice::Mute,
            fine: false,
        }),
        Choice::exact(A::MediaKey {
            key: MediaKeyChoice::BrightnessUp,
            fine: false,
        })
        .weight(2),
        Choice::exact(A::MediaKey {
            key: MediaKeyChoice::BrightnessDown,
            fine: false,
        }),
        Choice::exact(A::AdvanceAndFireTimers { dt_ms: 1_600 }).weight(3),
        Choice::exact(A::AdvanceAndFireTimers { dt_ms: 65_000 }),
        Choice::exact(A::CancelOsdByClose).weight(2),
        Choice::exact(A::WriteWasm { valid: false }).weight(2),
        Choice::exact(A::WriteWasm { valid: true }).weight(3),
        Choice::exact(A::ReloadPlugins).weight(4),
        Choice::exact(A::SwitchManifestProfile {
            profile: ManifestProfile::Reduced,
        })
        .weight(2),
        Choice::exact(A::SwitchManifestProfile {
            profile: ManifestProfile::Full,
        })
        .weight(2),
        Choice::exact(A::ToggleEnabled { enabled: false }).weight(2),
        Choice::exact(A::ToggleEnabled { enabled: true }).weight(3),
        Choice::exact(A::ExhaustRestartBudget).weight(2),
        Choice::exact(A::ApplyTheme {
            bg: "solid".to_owned(),
        }),
        Choice::exact(A::ApplyTheme {
            bg: "none".to_owned(),
        }),
        Choice::exact(A::IpcTree {
            target: "builtin.bar:main".to_owned(),
        }),
        Choice::exact(A::IpcTree {
            target: "user.probe:bar".to_owned(),
        })
        .weight(2),
        Choice::exact(A::IpcTree {
            target: "user.probe:main".to_owned(),
        })
        .weight(2),
        Choice::exact(A::IpcTree {
            target: "user.probe:osd".to_owned(),
        }),
        Choice::exact(A::IpcClick {
            target: "user.probe:bar".to_owned(),
            key: "Probe".to_owned(),
        })
        .weight(2),
        Choice::exact(A::IpcClick {
            target: "user.probe:main".to_owned(),
            key: "Radio Power".to_owned(),
        }),
        Choice::exact(A::IpcScroll { dy: 12 }),
        Choice::exact(A::IpcAction {
            name: "Audio Mute".to_owned(),
        }),
        Choice::exact(A::IpcAction {
            name: "Hide Surfaces".to_owned(),
        }),
        Choice::exact(A::IpcAction {
            name: "Refresh All".to_owned(),
        }),
        Choice::exact(A::TickFeeds { dt_ms: 1_000 }).weight(2),
    ]
}
