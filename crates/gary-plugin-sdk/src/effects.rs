//! Pure-data host effects returned from plugin state transitions.

use crate::domain::{AwakeMode, Millis, NowPlayingCommand, Percent, PowerAction, Scope};

/// Single effect requested by a plugin transition and executed by the host runtime.
#[must_use]
#[derive(Clone, Debug)]
pub enum Effect {
    ScreenSummon(String),
    ScreenHide(String),
    ScreenToggle(String),
    TimerAfter(Millis),
    TimerCancel(u64),
    AudioSetVolume {
        volume: Percent,
        scope: Scope,
    },
    AudioSetMuted {
        muted: bool,
        scope: Scope,
    },
    AudioSetDefaultDevice {
        id: String,
        scope: Scope,
    },
    AudioLoadAirplay,
    AudioSelectAirplay(String),
    BrightnessSet {
        level: Percent,
        display: Option<String>,
    },
    BluetoothSetPower(bool),
    BluetoothDiscover(bool),
    BluetoothConnect(String),
    BluetoothDisconnect(String),
    BluetoothPair(String),
    NowPlayingControl(NowPlayingCommand),
    NowPlayingSeek(f64),
    WifiSetPower(bool),
    WifiScan,
    WifiJoin {
        ssid: String,
        password: Option<String>,
    },
    WifiForget(String),
    PowerSetAwake(AwakeMode),
    PowerExecute(PowerAction),
    LogInfo(String),
    LogWarn(String),
    LogError(String),
}

impl PartialEq for Effect {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::ScreenSummon(a), Self::ScreenSummon(b))
            | (Self::ScreenHide(a), Self::ScreenHide(b))
            | (Self::ScreenToggle(a), Self::ScreenToggle(b))
            | (Self::AudioSelectAirplay(a), Self::AudioSelectAirplay(b))
            | (Self::BluetoothConnect(a), Self::BluetoothConnect(b))
            | (Self::BluetoothDisconnect(a), Self::BluetoothDisconnect(b))
            | (Self::BluetoothPair(a), Self::BluetoothPair(b))
            | (Self::WifiForget(a), Self::WifiForget(b))
            | (Self::LogInfo(a), Self::LogInfo(b))
            | (Self::LogWarn(a), Self::LogWarn(b))
            | (Self::LogError(a), Self::LogError(b)) => a == b,
            (Self::TimerAfter(a), Self::TimerAfter(b)) => a == b,
            (Self::TimerCancel(a), Self::TimerCancel(b)) => a == b,
            (
                Self::AudioSetVolume {
                    volume: av,
                    scope: a_s,
                },
                Self::AudioSetVolume {
                    volume: bv,
                    scope: b_s,
                },
            ) => av == bv && a_s == b_s,
            (
                Self::AudioSetMuted {
                    muted: am,
                    scope: a_s,
                },
                Self::AudioSetMuted {
                    muted: bm,
                    scope: b_s,
                },
            ) => am == bm && a_s == b_s,
            (
                Self::AudioSetDefaultDevice { id: ai, scope: a_s },
                Self::AudioSetDefaultDevice { id: bi, scope: b_s },
            ) => ai == bi && a_s == b_s,
            (Self::AudioLoadAirplay, Self::AudioLoadAirplay) | (Self::WifiScan, Self::WifiScan) => {
                true
            }
            (
                Self::BrightnessSet {
                    level: al,
                    display: ad,
                },
                Self::BrightnessSet {
                    level: bl,
                    display: bd,
                },
            ) => al == bl && ad == bd,
            (Self::BluetoothSetPower(a), Self::BluetoothSetPower(b))
            | (Self::BluetoothDiscover(a), Self::BluetoothDiscover(b))
            | (Self::WifiSetPower(a), Self::WifiSetPower(b)) => a == b,
            (Self::NowPlayingControl(a), Self::NowPlayingControl(b)) => a == b,
            (Self::NowPlayingSeek(a), Self::NowPlayingSeek(b)) => a.to_bits() == b.to_bits(),
            (
                Self::WifiJoin {
                    ssid: a_s,
                    password: ap,
                },
                Self::WifiJoin {
                    ssid: b_s,
                    password: bp,
                },
            ) => a_s == b_s && ap == bp,
            (Self::PowerSetAwake(a), Self::PowerSetAwake(b)) => a == b,
            (Self::PowerExecute(a), Self::PowerExecute(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for Effect {}

/// Ordered list of pure-data [`Effect`]s with chainable builders.
#[must_use]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effects(Vec<Effect>);

impl Effects {
    pub const fn none() -> Self {
        Self(Vec::new())
    }

    pub fn one(effect: Effect) -> Self {
        Self(vec![effect])
    }

    pub fn into_vec(self) -> Vec<Effect> {
        self.0
    }

    #[must_use]
    pub fn as_slice(&self) -> &[Effect] {
        &self.0
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn push(mut self, effect: Effect) -> Self {
        self.0.push(effect);
        self
    }

    pub fn push_if(mut self, cond: bool, effect: Effect) -> Self {
        if cond {
            self.0.push(effect);
        }
        self
    }

    pub fn screen_summon(self, surface: impl Into<String>) -> Self {
        self.push(Effect::ScreenSummon(surface.into()))
    }

    pub fn screen_hide(self, surface: impl Into<String>) -> Self {
        self.push(Effect::ScreenHide(surface.into()))
    }

    pub fn screen_toggle(self, surface: impl Into<String>) -> Self {
        self.push(Effect::ScreenToggle(surface.into()))
    }

    pub fn timer_after(self, delay: Millis) -> Self {
        self.push(Effect::TimerAfter(delay))
    }

    pub fn timer_cancel(self, token: u64) -> Self {
        self.push(Effect::TimerCancel(token))
    }

    pub fn audio_set_volume(self, volume: Percent, scope: Scope) -> Self {
        self.push(Effect::AudioSetVolume { volume, scope })
    }

    pub fn audio_set_muted(self, muted: bool, scope: Scope) -> Self {
        self.push(Effect::AudioSetMuted { muted, scope })
    }

    pub fn audio_set_default_device(self, id: impl Into<String>, scope: Scope) -> Self {
        self.push(Effect::AudioSetDefaultDevice {
            id: id.into(),
            scope,
        })
    }

    pub fn audio_load_airplay(self) -> Self {
        self.push(Effect::AudioLoadAirplay)
    }

    pub fn audio_select_airplay(self, name: impl Into<String>) -> Self {
        self.push(Effect::AudioSelectAirplay(name.into()))
    }

    pub fn brightness_set(self, level: Percent, display: Option<String>) -> Self {
        self.push(Effect::BrightnessSet { level, display })
    }

    pub fn bluetooth_set_power(self, enabled: bool) -> Self {
        self.push(Effect::BluetoothSetPower(enabled))
    }

    pub fn bluetooth_discover(self, enabled: bool) -> Self {
        self.push(Effect::BluetoothDiscover(enabled))
    }

    pub fn bluetooth_connect(self, address: impl Into<String>) -> Self {
        self.push(Effect::BluetoothConnect(address.into()))
    }

    pub fn bluetooth_disconnect(self, address: impl Into<String>) -> Self {
        self.push(Effect::BluetoothDisconnect(address.into()))
    }

    pub fn bluetooth_pair(self, address: impl Into<String>) -> Self {
        self.push(Effect::BluetoothPair(address.into()))
    }

    pub fn now_playing_control(self, cmd: NowPlayingCommand) -> Self {
        self.push(Effect::NowPlayingControl(cmd))
    }

    pub fn now_playing_seek(self, seconds: f64) -> Self {
        self.push(Effect::NowPlayingSeek(seconds))
    }

    pub fn wifi_set_power(self, enabled: bool) -> Self {
        self.push(Effect::WifiSetPower(enabled))
    }

    pub fn wifi_scan(self) -> Self {
        self.push(Effect::WifiScan)
    }

    pub fn wifi_join(self, ssid: impl Into<String>, password: Option<String>) -> Self {
        self.push(Effect::WifiJoin {
            ssid: ssid.into(),
            password,
        })
    }

    pub fn wifi_forget(self, ssid: impl Into<String>) -> Self {
        self.push(Effect::WifiForget(ssid.into()))
    }

    pub fn power_set_awake(self, mode: AwakeMode) -> Self {
        self.push(Effect::PowerSetAwake(mode))
    }

    pub fn power_execute(self, action: PowerAction) -> Self {
        self.push(Effect::PowerExecute(action))
    }
}

impl From<Effect> for Effects {
    fn from(effect: Effect) -> Self {
        Self::one(effect)
    }
}

impl From<Vec<Effect>> for Effects {
    fn from(effects: Vec<Effect>) -> Self {
        Self(effects)
    }
}
