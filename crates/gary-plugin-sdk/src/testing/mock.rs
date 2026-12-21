//! In-memory mock host recording emitted [`Effect`]s.

use std::collections::BTreeSet;
use std::num::NonZeroU64;

use crate::domain::{
    AirplayTarget, AudioSnapshot, AwakeMode, BluetoothPowered, BluetoothRadioState,
    BluetoothSnapshot, BrightnessSnapshot, DeviceKind, DeviceState, DeviceSummary, DisplayLevel,
    Level, NowPlayingCommand, NowPlayingSnapshot, Percent, Scope, TimerToken, Transport,
    WifiNetwork, WifiRadioState, WifiSnapshot,
};
use crate::effects::Effect;
use crate::plugin::{EffectRunner, Input, InvariantViolation};

/// Faithful in-memory host used by [`super::Harness`] and [`super::fuzz_plugin`].
pub struct MockHost {
    pub audio: AudioSnapshot,
    pub brightness: BrightnessSnapshot,
    pub bluetooth: BluetoothSnapshot,
    pub now_playing: NowPlayingSnapshot,
    pub wifi: WifiSnapshot,
    pub wifi_networks: Vec<WifiNetwork>,
    pub power_awake: AwakeMode,
    pub airplay_targets: Vec<AirplayTarget>,
    pub fail_next_effect: Option<String>,
    pub recorded_effects: Vec<Effect>,
    pub active_timers: BTreeSet<TimerToken>,
    pub next_timer_token: NonZeroU64,
    pub logs: Vec<String>,
}

impl Default for MockHost {
    fn default() -> Self {
        Self::new()
    }
}

impl MockHost {
    /// Creates a mock host pre-populated with representative macOS hardware fixtures.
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
            bluetooth: BluetoothSnapshot::default(),
            now_playing: None,
            wifi: WifiSnapshot::default(),
            wifi_networks: vec![
                WifiNetwork {
                    ssid: "Home".to_owned(),
                    bssid: Some("00:11:22:33:44:55".to_owned()),
                    rssi_dbm: -52,
                    noise_dbm: -90,
                    channel: Some(36),
                    secure: true,
                    known: true,
                },
                WifiNetwork {
                    ssid: "Guest".to_owned(),
                    bssid: None,
                    rssi_dbm: -68,
                    noise_dbm: -92,
                    channel: Some(6),
                    secure: false,
                    known: false,
                },
            ],
            power_awake: AwakeMode::Off,
            airplay_targets: vec![AirplayTarget {
                name: "Living Room".to_owned(),
                selected: false,
            }],
            fail_next_effect: None,
            recorded_effects: Vec::new(),
            active_timers: BTreeSet::new(),
            next_timer_token: NonZeroU64::MIN,
            logs: Vec::new(),
        }
    }

    /// Verifies mock host invariants across simulated hardware state and active timers.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        for token in &self.active_timers {
            if token.get() >= self.next_timer_token.get() {
                return Err(InvariantViolation(format!(
                    "active timer {token} must be < next_timer_token {}",
                    self.next_timer_token
                )));
            }
        }
        if let Some(track) = &self.now_playing {
            if let Some(elapsed) = track.elapsed_secs
                && (!elapsed.value().is_finite() || elapsed.value() < 0.0)
            {
                return Err(InvariantViolation(
                    "mock host now_playing.elapsed_secs must be finite and >= 0.0".to_owned(),
                ));
            }
            if let Some(duration) = track.duration_secs
                && (!duration.value().is_finite() || duration.value() < 0.0)
            {
                return Err(InvariantViolation(
                    "mock host now_playing.duration_secs must be finite and >= 0.0".to_owned(),
                ));
            }
        }
        if let WifiRadioState::Connected(conn) = &self.wifi.radio
            && let Some(rate) = conn.transmit_rate_mbps
            && (!rate.value().is_finite() || rate.value() < 0.0)
        {
            return Err(InvariantViolation(
                "mock host wifi.transmit_rate_mbps must be finite and >= 0.0".to_owned(),
            ));
        }
        Ok(())
    }
}

const fn is_infallible(effect: &Effect) -> bool {
    match effect {
        Effect::SurfaceSummon(_)
        | Effect::SurfaceHide(_)
        | Effect::SurfaceToggle(_)
        | Effect::TimerAfter(_)
        | Effect::TimerCancel(_)
        | Effect::LogInfo(_)
        | Effect::LogWarn(_)
        | Effect::LogError(_) => true,
        Effect::AudioSetVolume { .. }
        | Effect::AudioSetMuted { .. }
        | Effect::AudioSetDefaultDevice { .. }
        | Effect::AudioLoadAirplay
        | Effect::AudioSelectAirplay(_)
        | Effect::BrightnessSet { .. }
        | Effect::BluetoothSetPower(_)
        | Effect::BluetoothDiscover(_)
        | Effect::BluetoothConnect(_)
        | Effect::BluetoothDisconnect(_)
        | Effect::BluetoothPair(_)
        | Effect::BluetoothRequestAccess
        | Effect::NowPlayingControl(_)
        | Effect::NowPlayingSeek(_)
        | Effect::WifiSetPower(_)
        | Effect::WifiScan
        | Effect::WifiJoin { .. }
        | Effect::WifiForget(_)
        | Effect::WifiRequestLocation
        | Effect::PowerSetAwake(_)
        | Effect::PowerExecute(_) => false,
    }
}

impl EffectRunner for MockHost {
    fn run<E>(&mut self, effect: Effect) -> Option<Input<E>> {
        self.recorded_effects.push(effect.clone());
        if !is_infallible(&effect)
            && let Some(msg) = self.fail_next_effect.take()
        {
            return Some(Input::EffectFailed(msg));
        }
        match effect {
            Effect::SurfaceSummon(_) | Effect::SurfaceHide(_) | Effect::SurfaceToggle(_) => None,
            Effect::TimerAfter(_) => {
                let token = TimerToken::from_non_zero(self.next_timer_token);
                self.next_timer_token = self
                    .next_timer_token
                    .checked_add(1)
                    .unwrap_or(NonZeroU64::MIN);
                self.active_timers.insert(token);
                Some(Input::TimerScheduled(token))
            }
            Effect::TimerCancel(token) => {
                self.active_timers.remove(&token);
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
            Effect::AudioSetVolume { volume, scope } => {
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
            Effect::AudioLoadAirplay => Some(Input::AirplayLoaded(self.airplay_targets.clone())),
            Effect::AudioSelectAirplay(name) => {
                for target in &mut self.airplay_targets {
                    target.selected = target.name == name;
                }
                None
            }
            Effect::BrightnessSet { level, display } => {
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
                self.bluetooth.radio = if enabled {
                    match &self.bluetooth.radio {
                        BluetoothRadioState::On(existing) => {
                            BluetoothRadioState::On(existing.clone())
                        }
                        BluetoothRadioState::Unavailable | BluetoothRadioState::Off => {
                            BluetoothRadioState::On(BluetoothPowered::default())
                        }
                    }
                } else {
                    BluetoothRadioState::Off
                };
                None
            }
            Effect::BluetoothConnect(address) => {
                if let BluetoothRadioState::On(powered) = &mut self.bluetooth.radio
                    && let Some(dev) = powered.devices.iter_mut().find(|d| d.address == address)
                {
                    dev.connected = true;
                }
                None
            }
            Effect::BluetoothDisconnect(address) => {
                if let BluetoothRadioState::On(powered) = &mut self.bluetooth.radio
                    && let Some(dev) = powered.devices.iter_mut().find(|d| d.address == address)
                {
                    dev.connected = false;
                }
                None
            }
            Effect::NowPlayingControl(cmd) => {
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
                if let Some(track) = self.now_playing.as_mut() {
                    track.elapsed_secs = Some(seconds);
                }
                None
            }
            Effect::WifiSetPower(enabled) => {
                self.wifi.radio = if enabled {
                    WifiRadioState::Disconnected
                } else {
                    WifiRadioState::Off
                };
                None
            }
            Effect::WifiScan => Some(Input::WifiScanned(self.wifi_networks.clone())),
            Effect::PowerSetAwake(mode) => {
                self.power_awake = mode;
                None
            }
            Effect::BluetoothDiscover(_)
            | Effect::BluetoothPair(_)
            | Effect::BluetoothRequestAccess
            | Effect::WifiJoin { .. }
            | Effect::WifiForget(_)
            | Effect::WifiRequestLocation
            | Effect::PowerExecute(_) => None,
        }
    }
}
