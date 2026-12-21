use gary_wasm::wit::{
    audio, battery, bluetooth, brightness, clock, events, focus, now_playing, power, ui, wifi,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FloatSample {
    Zero,
    Quarter,
    Half,
    One,
    NegOver,
    PosOver,
    OverHundred,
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
            Self::OverHundred => 150.0,
            Self::Nan => f32::NAN,
            Self::PosInf => f32::INFINITY,
            Self::NegInf => f32::NEG_INFINITY,
            Self::Huge => f32::MAX,
        }
    }

    pub const fn value_f64(self) -> f64 {
        match self {
            Self::Zero => 0.0,
            Self::Quarter => 0.25,
            Self::Half => 0.5,
            Self::One => 1.0,
            Self::NegOver => -1.5,
            Self::PosOver => 2.5,
            Self::OverHundred => 150.0,
            Self::Nan => f64::NAN,
            Self::PosInf => f64::INFINITY,
            Self::NegInf => f64::NEG_INFINITY,
            Self::Huge => f64::MAX,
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

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DragPhaseKind {
    Start,
    Move,
    Commit,
    Cancel,
}

impl DragPhaseKind {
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
pub enum AwakeModeKind {
    Off,
    System,
    Display,
}

impl AwakeModeKind {
    pub const fn to_wit(self) -> power::AwakeMode {
        match self {
            Self::Off => power::AwakeMode::Off,
            Self::System => power::AwakeMode::System,
            Self::Display => power::AwakeMode::Display,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioTransportKind {
    BuiltIn,
    Bluetooth,
    Airplay,
    Usb,
    Hdmi,
    Other,
}

impl AudioTransportKind {
    const fn to_wit(self) -> audio::Transport {
        match self {
            Self::BuiltIn => audio::Transport::BuiltIn,
            Self::Bluetooth => audio::Transport::Bluetooth,
            Self::Airplay => audio::Transport::Airplay,
            Self::Usb => audio::Transport::Usb,
            Self::Hdmi => audio::Transport::Hdmi,
            Self::Other => audio::Transport::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AirplayResultKind {
    Populated,
    BlankName,
    Empty,
    ErrMsg,
    ErrBlank,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BluetoothRadioKind {
    Unavailable,
    Off,
    OnNormal,
    OnHostile,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatteryKind {
    Absent,
    OnBattery,
    ChargingFull,
    OverHundred,
    Negative,
    Nan,
    PosInf,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusKind {
    Unavailable,
    Inactive,
    ActiveWork,
    ActiveBlank,
    ActiveWhitespace,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NowPlayingKind {
    None,
    Playing,
    PausedNoArt,
    Hostile,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WifiRadioKind {
    Unavailable,
    Off,
    Disconnected,
    ConnectedNormal,
    ConnectedHostile,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WifiScanResultKind {
    Populated,
    BlankSsid,
    Empty,
    ErrMsg,
    ErrBlank,
}

pub fn build_clock_update(
    unix: i64,
    hour: i64,
    minute: i64,
    second: i64,
    formatted: String,
) -> events::TopicUpdate {
    events::TopicUpdate::Clock(clock::Snapshot {
        unix,
        hour,
        minute,
        second,
        text: formatted.clone(),
        formatted,
    })
}

pub fn build_audio_update(
    volume: FloatSample,
    has_level: bool,
    muted: bool,
    has_output: bool,
    has_input: bool,
    transport_kind: AudioTransportKind,
    blank_names: bool,
) -> events::TopicUpdate {
    let transport = transport_kind.to_wit();
    let level = if !has_level {
        audio::Level::Unavailable
    } else if muted {
        audio::Level::Muted(volume.value())
    } else {
        audio::Level::Active(volume.value())
    };
    let out_id = if blank_names { "" } else { "probe-out" };
    let out_name = if blank_names {
        ""
    } else {
        "MacBook Pro Speakers"
    };
    let output = has_output.then(|| audio::DeviceState {
        id: out_id.to_owned(),
        name: out_name.to_owned(),
        transport,
        kind: audio::DeviceKind::Speaker,
        level,
    });
    let input = has_input.then(|| audio::DeviceState {
        id: if blank_names { "" } else { "probe-in" }.to_owned(),
        name: if blank_names {
            ""
        } else {
            "MacBook Pro Microphone"
        }
        .to_owned(),
        transport: audio::Transport::BuiltIn,
        kind: audio::DeviceKind::Microphone,
        level,
    });
    let devices = if has_output || has_input {
        vec![audio::DeviceSummary {
            id: out_id.to_owned(),
            name: out_name.to_owned(),
            transport,
            kind: audio::DeviceKind::Speaker,
            output: has_output,
            input: has_input,
        }]
    } else {
        Vec::new()
    };
    events::TopicUpdate::Audio(audio::Snapshot {
        devices,
        output,
        input,
    })
}

pub fn build_airplay_update(kind: AirplayResultKind) -> events::TopicUpdate {
    let res = match kind {
        AirplayResultKind::Populated => Ok(vec![
            audio::AirplayTarget {
                name: "Living Room".to_owned(),
                selected: true,
            },
            audio::AirplayTarget {
                name: "Studio Monitor".to_owned(),
                selected: false,
            },
        ]),
        AirplayResultKind::BlankName => Ok(vec![audio::AirplayTarget {
            name: String::new(),
            selected: false,
        }]),
        AirplayResultKind::Empty => Ok(Vec::new()),
        AirplayResultKind::ErrMsg => Err("airplay discovery timed out".to_owned()),
        AirplayResultKind::ErrBlank => Err(String::new()),
    };
    events::TopicUpdate::AirplayTargets(res)
}

pub fn build_brightness_update(
    level: FloatSample,
    has_value: bool,
    builtin: bool,
    display_id: String,
) -> events::TopicUpdate {
    events::TopicUpdate::Brightness(brightness::Snapshot {
        displays: vec![brightness::DisplayLevel {
            id: display_id,
            builtin,
            brightness: has_value.then_some(level.value()),
            control: has_value.then(|| "displayservices".to_owned()),
        }],
    })
}

pub fn build_bluetooth_update(kind: BluetoothRadioKind) -> events::TopicUpdate {
    let snap = match kind {
        BluetoothRadioKind::Unavailable => bluetooth::Snapshot {
            radio: bluetooth::RadioState::Unavailable,
            permission: bluetooth::Permission::Denied,
        },
        BluetoothRadioKind::Off => bluetooth::Snapshot {
            radio: bluetooth::RadioState::Off,
            permission: bluetooth::Permission::Allowed,
        },
        BluetoothRadioKind::OnNormal => bluetooth::Snapshot {
            radio: bluetooth::RadioState::On(bluetooth::PoweredState {
                devices: vec![bluetooth::Device {
                    address: "aa-bb-cc-dd-ee-ff".to_owned(),
                    name: Some("AirPods Pro".to_owned()),
                    connected: true,
                    battery: Some(85),
                }],
                nearby: vec![bluetooth::NearbyDevice {
                    address: "11-22-33-44-55-66".to_owned(),
                    name: Some("Magic Trackpad".to_owned()),
                }],
            }),
            permission: bluetooth::Permission::Allowed,
        },
        BluetoothRadioKind::OnHostile => bluetooth::Snapshot {
            radio: bluetooth::RadioState::On(bluetooth::PoweredState {
                devices: vec![bluetooth::Device {
                    address: String::new(),
                    name: Some(String::new()),
                    connected: false,
                    battery: Some(255),
                }],
                nearby: vec![bluetooth::NearbyDevice {
                    address: String::new(),
                    name: None,
                }],
            }),
            permission: bluetooth::Permission::Unknown,
        },
    };
    events::TopicUpdate::Bluetooth(snap)
}

pub fn build_battery_update(kind: BatteryKind) -> events::TopicUpdate {
    let snap = match kind {
        BatteryKind::Absent => battery::Snapshot::Absent,
        BatteryKind::OnBattery => battery::Snapshot::Present(battery::Cell {
            percent: 0.72,
            source: battery::PowerSource::Battery,
            charging: false,
        }),
        BatteryKind::ChargingFull => battery::Snapshot::Present(battery::Cell {
            percent: 1.0,
            source: battery::PowerSource::Ac,
            charging: true,
        }),
        BatteryKind::OverHundred => battery::Snapshot::Present(battery::Cell {
            percent: FloatSample::OverHundred.value(),
            source: battery::PowerSource::Ac,
            charging: true,
        }),
        BatteryKind::Negative => battery::Snapshot::Present(battery::Cell {
            percent: FloatSample::NegOver.value(),
            source: battery::PowerSource::Battery,
            charging: false,
        }),
        BatteryKind::Nan => battery::Snapshot::Present(battery::Cell {
            percent: FloatSample::Nan.value(),
            source: battery::PowerSource::Battery,
            charging: false,
        }),
        BatteryKind::PosInf => battery::Snapshot::Present(battery::Cell {
            percent: FloatSample::PosInf.value(),
            source: battery::PowerSource::Ac,
            charging: false,
        }),
    };
    events::TopicUpdate::Battery(snap)
}

pub fn build_focus_update(kind: FocusKind) -> events::TopicUpdate {
    let snap = match kind {
        FocusKind::Unavailable => focus::Snapshot::Unavailable,
        FocusKind::Inactive => focus::Snapshot::Available(focus::Mode::Inactive),
        FocusKind::ActiveWork => focus::Snapshot::Available(focus::Mode::Active("Work".to_owned())),
        FocusKind::ActiveBlank => focus::Snapshot::Available(focus::Mode::Active(String::new())),
        FocusKind::ActiveWhitespace => {
            focus::Snapshot::Available(focus::Mode::Active("   ".to_owned()))
        }
    };
    events::TopicUpdate::Focus(snap)
}

pub fn build_now_playing_update(kind: NowPlayingKind) -> events::TopicUpdate {
    let snap = match kind {
        NowPlayingKind::None => None,
        NowPlayingKind::Playing => Some(now_playing::Track {
            title: "Probe Anthem".to_owned(),
            artist: Some("Gary".to_owned()),
            album: Some("Determinism".to_owned()),
            playing: true,
            elapsed_secs: Some(42.5),
            duration_secs: Some(210.0),
            has_artwork: true,
        }),
        NowPlayingKind::PausedNoArt => Some(now_playing::Track {
            title: "Quiet Interlude".to_owned(),
            artist: None,
            album: None,
            playing: false,
            elapsed_secs: Some(0.0),
            duration_secs: None,
            has_artwork: false,
        }),
        NowPlayingKind::Hostile => Some(now_playing::Track {
            title: String::new(),
            artist: Some(String::new()),
            album: Some(" ".to_owned()),
            playing: true,
            elapsed_secs: Some(FloatSample::Nan.value_f64()),
            duration_secs: Some(FloatSample::NegInf.value_f64()),
            has_artwork: true,
        }),
    };
    events::TopicUpdate::NowPlaying(snap)
}

pub fn build_wifi_update(kind: WifiRadioKind) -> events::TopicUpdate {
    let snap = match kind {
        WifiRadioKind::Unavailable => wifi::Snapshot {
            radio: wifi::RadioState::Unavailable,
            location: wifi::LocationPermission::NotDetermined,
            interface_name: None,
        },
        WifiRadioKind::Off => wifi::Snapshot {
            radio: wifi::RadioState::Off,
            location: wifi::LocationPermission::Denied,
            interface_name: Some("en0".to_owned()),
        },
        WifiRadioKind::Disconnected => wifi::Snapshot {
            radio: wifi::RadioState::Disconnected,
            location: wifi::LocationPermission::Restricted,
            interface_name: Some("en0".to_owned()),
        },
        WifiRadioKind::ConnectedNormal => wifi::Snapshot {
            radio: wifi::RadioState::Connected(wifi::Connection {
                ssid: Some("ProbeNet".to_owned()),
                rssi_dbm: Some(-52),
                transmit_rate_mbps: Some(866.0),
            }),
            location: wifi::LocationPermission::Allowed,
            interface_name: Some("en0".to_owned()),
        },
        WifiRadioKind::ConnectedHostile => wifi::Snapshot {
            radio: wifi::RadioState::Connected(wifi::Connection {
                ssid: Some(String::new()),
                rssi_dbm: Some(i32::MIN),
                transmit_rate_mbps: Some(FloatSample::Nan.value_f64()),
            }),
            location: wifi::LocationPermission::Allowed,
            interface_name: Some(String::new()),
        },
    };
    events::TopicUpdate::Wifi(snap)
}

pub fn build_wifi_scan_update(kind: WifiScanResultKind) -> events::TopicUpdate {
    let res = match kind {
        WifiScanResultKind::Populated => Ok(vec![
            wifi::Network {
                ssid: "ProbeNet".to_owned(),
                bssid: Some("aa:bb:cc:dd:ee:01".to_owned()),
                rssi_dbm: -48,
                noise_dbm: -92,
                channel: Some(36),
                secure: true,
                known: true,
            },
            wifi::Network {
                ssid: "CafeGuest".to_owned(),
                bssid: None,
                rssi_dbm: -75,
                noise_dbm: -90,
                channel: Some(6),
                secure: false,
                known: false,
            },
        ]),
        WifiScanResultKind::BlankSsid => Ok(vec![wifi::Network {
            ssid: String::new(),
            bssid: Some(String::new()),
            rssi_dbm: i32::MIN,
            noise_dbm: i32::MAX,
            channel: Some(-1),
            secure: true,
            known: false,
        }]),
        WifiScanResultKind::Empty => Ok(Vec::new()),
        WifiScanResultKind::ErrMsg => Err("wifi interface busy".to_owned()),
        WifiScanResultKind::ErrBlank => Err(String::new()),
    };
    events::TopicUpdate::WifiScan(res)
}

pub fn build_power_awake_update(mode: AwakeModeKind) -> events::TopicUpdate {
    events::TopicUpdate::PowerAwake(mode.to_wit())
}
