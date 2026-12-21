//! In-memory mock host recording emitted [`Effect`]s.

use std::collections::BTreeSet;

use crate::domain::{
    AirplayTarget, AudioSnapshot, AwakeMode, BatterySnapshot, BluetoothSnapshot,
    BrightnessSnapshot, ClockSnapshot, DeviceKind, DeviceState, DeviceSummary, DisplayLevel,
    FocusSnapshot, Level, NowPlayingCommand, NowPlayingSnapshot, Percent, Scope, Transport,
    WifiNetwork, WifiRadioState, WifiSnapshot,
};
use crate::effects::Effect;
use crate::plugin::{EffectRunner, Input};

/// Faithful in-memory host used by [`super::Harness`] and [`super::fuzz_plugin`].
pub struct MockHost {
    pub audio: AudioSnapshot,
    pub brightness: BrightnessSnapshot,
    pub clock: ClockSnapshot,
    pub bluetooth: BluetoothSnapshot,
    pub battery: BatterySnapshot,
    pub focus: FocusSnapshot,
    pub now_playing: NowPlayingSnapshot,
    pub wifi: WifiSnapshot,
    pub wifi_networks: Vec<WifiNetwork>,
    pub power_awake: AwakeMode,
    pub airplay_targets: Vec<AirplayTarget>,
    pub fail_next_effect: Option<String>,
    pub recorded_effects: Vec<Effect>,
    pub active_timers: BTreeSet<u64>,
    pub next_timer_token: u64,
    pub logs: Vec<String>,
}

impl Default for MockHost {
    fn default() -> Self {
        Self::new()
    }
}

impl MockHost {
    #[must_use]
    pub fn new() -> Self {
        Self {
            audio: AudioSnapshot {
                devices: vec![
                    DeviceSummary {
                        id: "builtin-out".to_owned(),
                        name: "MacBook Pro Speakers".to_owned(),
                        transport: Transport::BuiltIn,
                        kind: DeviceKind::Speaker,
                        output: true,
                        input: false,
                    },
                    DeviceSummary {
                        id: "airpods".to_owned(),
                        name: "AirPods Pro".to_owned(),
                        transport: Transport::Bluetooth,
                        kind: DeviceKind::Headphones,
                        output: true,
                        input: false,
                    },
                    DeviceSummary {
                        id: "builtin-mic".to_owned(),
                        name: "MacBook Pro Microphone".to_owned(),
                        transport: Transport::BuiltIn,
                        kind: DeviceKind::Microphone,
                        output: false,
                        input: true,
                    },
                ],
                output: Some(DeviceState {
                    id: "builtin-out".to_owned(),
                    name: "MacBook Pro Speakers".to_owned(),
                    transport: Transport::BuiltIn,
                    kind: DeviceKind::Speaker,
                    level: Level::Active(Percent::clamped(0.5)),
                }),
                input: Some(DeviceState {
                    id: "builtin-mic".to_owned(),
                    name: "MacBook Pro Microphone".to_owned(),
                    transport: Transport::BuiltIn,
                    kind: DeviceKind::Microphone,
                    level: Level::Active(Percent::clamped(0.6)),
                }),
            },
            brightness: BrightnessSnapshot {
                displays: vec![DisplayLevel {
                    id: "builtin-display".to_owned(),
                    builtin: true,
                    brightness: Some(Percent::clamped(0.5)),
                    control: Some("displayservices".to_owned()),
                }],
            },
            clock: ClockSnapshot {
                unix: 1_700_000_000,
                hour: 12,
                minute: 34,
                second: 56,
                text: "12:34".to_owned(),
                formatted: "12:34".to_owned(),
            },
            bluetooth: BluetoothSnapshot::default(),
            battery: BatterySnapshot::default(),
            focus: FocusSnapshot::default(),
            now_playing: None,
            wifi: WifiSnapshot::default(),
            wifi_networks: Vec::new(),
            power_awake: AwakeMode::Off,
            airplay_targets: vec![AirplayTarget {
                name: "Living Room".to_owned(),
                selected: false,
            }],
            fail_next_effect: None,
            recorded_effects: Vec::new(),
            active_timers: BTreeSet::new(),
            next_timer_token: 1,
            logs: Vec::new(),
        }
    }
}

impl EffectRunner for MockHost {
    fn run<E>(&mut self, effect: Effect) -> Option<Input<E>> {
        self.recorded_effects.push(effect.clone());
        match effect {
            Effect::ScreenSummon(_) | Effect::ScreenHide(_) | Effect::ScreenToggle(_) => None,
            Effect::TimerAfter(_) => {
                let token = self.next_timer_token;
                self.next_timer_token = self.next_timer_token.saturating_add(1);
                self.active_timers.insert(token);
                Some(Input::TimerScheduled(token))
            }
            Effect::TimerCancel(token) => {
                self.active_timers.remove(&token);
                None
            }
            Effect::AudioSetVolume { volume, scope } => {
                if let Some(msg) = self.fail_next_effect.take() {
                    return Some(Input::EffectFailed(msg));
                }
                let target = match scope {
                    Scope::Output => self.audio.output.as_mut(),
                    Scope::Input => self.audio.input.as_mut(),
                };
                if let Some(dev) = target {
                    dev.level = match dev.level {
                        Level::Muted(_) => Level::Muted(volume),
                        Level::Active(_) | Level::Unavailable => Level::Active(volume),
                    };
                }
                None
            }
            Effect::AudioSetMuted { muted, scope } => {
                if let Some(msg) = self.fail_next_effect.take() {
                    return Some(Input::EffectFailed(msg));
                }
                let target = match scope {
                    Scope::Output => self.audio.output.as_mut(),
                    Scope::Input => self.audio.input.as_mut(),
                };
                if let Some(dev) = target {
                    let v = dev.level.raw_percent().unwrap_or(Percent::ZERO);
                    dev.level = if muted {
                        Level::Muted(v)
                    } else {
                        Level::Active(v)
                    };
                }
                None
            }
            Effect::AudioSetDefaultDevice { id, scope } => {
                if let Some(msg) = self.fail_next_effect.take() {
                    return Some(Input::EffectFailed(msg));
                }
                if let Some(summary) = self.audio.devices.iter().find(|d| d.id == id).cloned() {
                    let slot = match scope {
                        Scope::Output => &mut self.audio.output,
                        Scope::Input => &mut self.audio.input,
                    };
                    let level = slot.as_ref().map_or(Level::Unavailable, |d| d.level);
                    *slot = Some(DeviceState {
                        id,
                        name: summary.name,
                        transport: summary.transport,
                        kind: summary.kind,
                        level,
                    });
                }
                None
            }
            Effect::AudioLoadAirplay => {
                if let Some(msg) = self.fail_next_effect.take() {
                    return Some(Input::EffectFailed(msg));
                }
                Some(Input::AirplayLoaded(self.airplay_targets.clone()))
            }
            Effect::AudioSelectAirplay(name) => {
                if let Some(msg) = self.fail_next_effect.take() {
                    return Some(Input::EffectFailed(msg));
                }
                for target in &mut self.airplay_targets {
                    target.selected = target.name == name;
                }
                None
            }
            Effect::BrightnessSet { level, display } => {
                if let Some(msg) = self.fail_next_effect.take() {
                    return Some(Input::EffectFailed(msg));
                }
                if let Some(d) = self
                    .brightness
                    .displays
                    .iter_mut()
                    .find(|d| display.as_deref().is_none_or(|id| d.id == id))
                {
                    d.brightness = Some(level);
                }
                None
            }
            Effect::BluetoothSetPower(enabled) => {
                if let Some(msg) = self.fail_next_effect.take() {
                    return Some(Input::EffectFailed(msg));
                }
                self.bluetooth.power = Some(enabled);
                None
            }
            Effect::BluetoothDiscover(_) => self.fail_next_effect.take().map(Input::EffectFailed),
            Effect::BluetoothConnect(address) => {
                if let Some(msg) = self.fail_next_effect.take() {
                    return Some(Input::EffectFailed(msg));
                }
                if let Some(dev) = self
                    .bluetooth
                    .devices
                    .iter_mut()
                    .find(|d| d.address == address)
                {
                    dev.connected = true;
                }
                None
            }
            Effect::BluetoothDisconnect(address) => {
                if let Some(msg) = self.fail_next_effect.take() {
                    return Some(Input::EffectFailed(msg));
                }
                if let Some(dev) = self
                    .bluetooth
                    .devices
                    .iter_mut()
                    .find(|d| d.address == address)
                {
                    dev.connected = false;
                }
                None
            }
            Effect::BluetoothPair(_) => self.fail_next_effect.take().map(Input::EffectFailed),
            Effect::NowPlayingControl(cmd) => {
                if let Some(msg) = self.fail_next_effect.take() {
                    return Some(Input::EffectFailed(msg));
                }
                if let Some(track) = self.now_playing.as_mut() {
                    match cmd {
                        NowPlayingCommand::Play => track.playing = true,
                        NowPlayingCommand::Pause => track.playing = false,
                        NowPlayingCommand::Toggle => track.playing = !track.playing,
                        NowPlayingCommand::Next | NowPlayingCommand::Previous => {}
                    }
                }
                None
            }
            Effect::NowPlayingSeek(seconds) => {
                if let Some(msg) = self.fail_next_effect.take() {
                    return Some(Input::EffectFailed(msg));
                }
                if let Some(track) = self.now_playing.as_mut() {
                    track.elapsed_secs = Some(seconds.max(0.0));
                }
                None
            }
            Effect::WifiSetPower(enabled) => {
                if let Some(msg) = self.fail_next_effect.take() {
                    return Some(Input::EffectFailed(msg));
                }
                self.wifi.radio = if enabled {
                    WifiRadioState::Disconnected
                } else {
                    WifiRadioState::Off
                };
                None
            }
            Effect::WifiScan => {
                if let Some(msg) = self.fail_next_effect.take() {
                    return Some(Input::EffectFailed(msg));
                }
                Some(Input::WifiScanned(self.wifi_networks.clone()))
            }
            Effect::WifiJoin { .. } | Effect::WifiForget(_) | Effect::PowerExecute(_) => {
                self.fail_next_effect.take().map(Input::EffectFailed)
            }
            Effect::PowerSetAwake(mode) => {
                if let Some(msg) = self.fail_next_effect.take() {
                    return Some(Input::EffectFailed(msg));
                }
                self.power_awake = mode;
                None
            }
            Effect::LogInfo(msg) => {
                self.logs.push(format!("INFO: {msg}"));
                None
            }
            Effect::LogWarn(msg) => {
                self.logs.push(format!("WARN: {msg}"));
                None
            }
            Effect::LogError(msg) => {
                self.logs.push(format!("ERROR: {msg}"));
                None
            }
        }
    }
}
