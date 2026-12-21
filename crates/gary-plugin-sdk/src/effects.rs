//! Pure-data host effects returned from plugin state transitions.

use std::fmt;

use crate::domain::{
    AwakeMode, Millis, NonNegF64, NowPlayingCommand, Percent, PowerAction, Scope, TimerToken,
};

/// Single effect requested by a plugin transition and executed by the host runtime.
#[must_use]
#[derive(Clone, PartialEq, Eq)]
pub enum Effect {
    SurfaceSummon(String),
    SurfaceHide(String),
    SurfaceToggle(String),
    TimerAfter(Millis),
    TimerCancel(TimerToken),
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
    BluetoothRequestAccess,
    NowPlayingControl(NowPlayingCommand),
    NowPlayingSeek(NonNegF64),
    WifiSetPower(bool),
    WifiScan,
    WifiJoin {
        ssid: String,
        password: Option<String>,
    },
    WifiForget(String),
    WifiRequestLocation,
    PowerSetAwake(AwakeMode),
    PowerExecute(PowerAction),
    LogInfo(String),
    LogWarn(String),
    LogError(String),
}

impl fmt::Debug for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SurfaceSummon(s) => f.debug_tuple("SurfaceSummon").field(s).finish(),
            Self::SurfaceHide(s) => f.debug_tuple("SurfaceHide").field(s).finish(),
            Self::SurfaceToggle(s) => f.debug_tuple("SurfaceToggle").field(s).finish(),
            Self::TimerAfter(d) => f.debug_tuple("TimerAfter").field(d).finish(),
            Self::TimerCancel(t) => f.debug_tuple("TimerCancel").field(t).finish(),
            Self::AudioSetVolume { volume, scope } => f
                .debug_struct("AudioSetVolume")
                .field("volume", volume)
                .field("scope", scope)
                .finish(),
            Self::AudioSetMuted { muted, scope } => f
                .debug_struct("AudioSetMuted")
                .field("muted", muted)
                .field("scope", scope)
                .finish(),
            Self::AudioSetDefaultDevice { id, scope } => f
                .debug_struct("AudioSetDefaultDevice")
                .field("id", id)
                .field("scope", scope)
                .finish(),
            Self::AudioLoadAirplay => f.write_str("AudioLoadAirplay"),
            Self::AudioSelectAirplay(n) => f.debug_tuple("AudioSelectAirplay").field(n).finish(),
            Self::BrightnessSet { level, display } => f
                .debug_struct("BrightnessSet")
                .field("level", level)
                .field("display", display)
                .finish(),
            Self::BluetoothSetPower(b) => f.debug_tuple("BluetoothSetPower").field(b).finish(),
            Self::BluetoothDiscover(b) => f.debug_tuple("BluetoothDiscover").field(b).finish(),
            Self::BluetoothConnect(a) => f.debug_tuple("BluetoothConnect").field(a).finish(),
            Self::BluetoothDisconnect(a) => f.debug_tuple("BluetoothDisconnect").field(a).finish(),
            Self::BluetoothPair(a) => f.debug_tuple("BluetoothPair").field(a).finish(),
            Self::BluetoothRequestAccess => f.write_str("BluetoothRequestAccess"),
            Self::NowPlayingControl(c) => f.debug_tuple("NowPlayingControl").field(c).finish(),
            Self::NowPlayingSeek(s) => f.debug_tuple("NowPlayingSeek").field(s).finish(),
            Self::WifiSetPower(b) => f.debug_tuple("WifiSetPower").field(b).finish(),
            Self::WifiScan => f.write_str("WifiScan"),
            Self::WifiJoin { ssid, password } => f
                .debug_struct("WifiJoin")
                .field("ssid", ssid)
                .field("password", &password.as_ref().map(|_| "<redacted>"))
                .finish(),
            Self::WifiForget(s) => f.debug_tuple("WifiForget").field(s).finish(),
            Self::WifiRequestLocation => f.write_str("WifiRequestLocation"),
            Self::PowerSetAwake(m) => f.debug_tuple("PowerSetAwake").field(m).finish(),
            Self::PowerExecute(a) => f.debug_tuple("PowerExecute").field(a).finish(),
            Self::LogInfo(m) => f.debug_tuple("LogInfo").field(m).finish(),
            Self::LogWarn(m) => f.debug_tuple("LogWarn").field(m).finish(),
            Self::LogError(m) => f.debug_tuple("LogError").field(m).finish(),
        }
    }
}

/// Ordered list of pure-data [`Effect`]s with chainable builders.
#[must_use]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effects(Vec<Effect>);

impl Effects {
    /// Returns an empty effect list.
    pub const fn none() -> Self {
        Self(Vec::new())
    }

    /// Wraps a single [`Effect`].
    pub fn one(effect: Effect) -> Self {
        Self(vec![effect])
    }

    /// Consumes the list and returns the underlying [`Vec<Effect>`].
    pub fn into_vec(self) -> Vec<Effect> {
        self.0
    }

    /// Borrows the queued effects as a slice.
    #[must_use]
    pub fn as_slice(&self) -> &[Effect] {
        &self.0
    }

    /// Returns `true` when no effects are queued.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Appends one effect to the list.
    pub fn push(mut self, effect: Effect) -> Self {
        self.0.push(effect);
        self
    }

    /// Appends `effect` only when `cond` is `true`.
    pub fn push_if(mut self, cond: bool, effect: Effect) -> Self {
        if cond {
            self.0.push(effect);
        }
        self
    }

    /// Appends [`Effect::SurfaceSummon`].
    pub fn surface_summon(self, surface: impl Into<String>) -> Self {
        self.push(Effect::SurfaceSummon(surface.into()))
    }

    /// Appends [`Effect::SurfaceHide`].
    pub fn surface_hide(self, surface: impl Into<String>) -> Self {
        self.push(Effect::SurfaceHide(surface.into()))
    }

    /// Appends [`Effect::SurfaceToggle`].
    pub fn surface_toggle(self, surface: impl Into<String>) -> Self {
        self.push(Effect::SurfaceToggle(surface.into()))
    }

    /// Appends [`Effect::TimerAfter`].
    pub fn timer_after(self, delay: Millis) -> Self {
        self.push(Effect::TimerAfter(delay))
    }

    /// Appends [`Effect::TimerCancel`].
    pub fn timer_cancel(self, token: TimerToken) -> Self {
        self.push(Effect::TimerCancel(token))
    }

    /// Appends [`Effect::AudioSetVolume`].
    pub fn audio_set_volume(self, volume: Percent, scope: Scope) -> Self {
        self.push(Effect::AudioSetVolume { volume, scope })
    }

    /// Appends [`Effect::AudioSetMuted`].
    pub fn audio_set_muted(self, muted: bool, scope: Scope) -> Self {
        self.push(Effect::AudioSetMuted { muted, scope })
    }

    /// Appends [`Effect::AudioSetDefaultDevice`].
    pub fn audio_set_default_device(self, id: impl Into<String>, scope: Scope) -> Self {
        self.push(Effect::AudioSetDefaultDevice {
            id: id.into(),
            scope,
        })
    }

    /// Appends [`Effect::AudioLoadAirplay`].
    pub fn audio_load_airplay(self) -> Self {
        self.push(Effect::AudioLoadAirplay)
    }

    /// Appends [`Effect::AudioSelectAirplay`].
    pub fn audio_select_airplay(self, name: impl Into<String>) -> Self {
        self.push(Effect::AudioSelectAirplay(name.into()))
    }

    /// Appends [`Effect::BrightnessSet`].
    pub fn brightness_set(self, level: Percent, display: Option<String>) -> Self {
        self.push(Effect::BrightnessSet { level, display })
    }

    /// Appends [`Effect::BluetoothSetPower`].
    pub fn bluetooth_set_power(self, enabled: bool) -> Self {
        self.push(Effect::BluetoothSetPower(enabled))
    }

    /// Appends [`Effect::BluetoothDiscover`].
    pub fn bluetooth_discover(self, enabled: bool) -> Self {
        self.push(Effect::BluetoothDiscover(enabled))
    }

    /// Appends [`Effect::BluetoothConnect`].
    pub fn bluetooth_connect(self, address: impl Into<String>) -> Self {
        self.push(Effect::BluetoothConnect(address.into()))
    }

    /// Appends [`Effect::BluetoothDisconnect`].
    pub fn bluetooth_disconnect(self, address: impl Into<String>) -> Self {
        self.push(Effect::BluetoothDisconnect(address.into()))
    }

    /// Appends [`Effect::BluetoothPair`].
    pub fn bluetooth_pair(self, address: impl Into<String>) -> Self {
        self.push(Effect::BluetoothPair(address.into()))
    }

    /// Appends [`Effect::BluetoothRequestAccess`].
    pub fn bluetooth_request_access(self) -> Self {
        self.push(Effect::BluetoothRequestAccess)
    }

    /// Appends [`Effect::NowPlayingControl`].
    pub fn now_playing_control(self, cmd: NowPlayingCommand) -> Self {
        self.push(Effect::NowPlayingControl(cmd))
    }

    /// Appends [`Effect::NowPlayingSeek`].
    pub fn now_playing_seek(self, seconds: NonNegF64) -> Self {
        self.push(Effect::NowPlayingSeek(seconds))
    }

    /// Appends [`Effect::WifiSetPower`].
    pub fn wifi_set_power(self, enabled: bool) -> Self {
        self.push(Effect::WifiSetPower(enabled))
    }

    /// Appends [`Effect::WifiScan`].
    pub fn wifi_scan(self) -> Self {
        self.push(Effect::WifiScan)
    }

    /// Appends [`Effect::WifiJoin`].
    pub fn wifi_join(self, ssid: impl Into<String>, password: Option<String>) -> Self {
        self.push(Effect::WifiJoin {
            ssid: ssid.into(),
            password,
        })
    }

    /// Appends [`Effect::WifiForget`].
    pub fn wifi_forget(self, ssid: impl Into<String>) -> Self {
        self.push(Effect::WifiForget(ssid.into()))
    }

    /// Appends [`Effect::WifiRequestLocation`].
    pub fn wifi_request_location(self) -> Self {
        self.push(Effect::WifiRequestLocation)
    }

    /// Appends [`Effect::PowerSetAwake`].
    pub fn power_set_awake(self, mode: AwakeMode) -> Self {
        self.push(Effect::PowerSetAwake(mode))
    }

    /// Appends [`Effect::PowerExecute`].
    pub fn power_execute(self, action: PowerAction) -> Self {
        self.push(Effect::PowerExecute(action))
    }

    /// Appends [`Effect::LogInfo`].
    pub fn log_info(self, message: impl Into<String>) -> Self {
        self.push(Effect::LogInfo(message.into()))
    }

    /// Appends [`Effect::LogWarn`].
    pub fn log_warn(self, message: impl Into<String>) -> Self {
        self.push(Effect::LogWarn(message.into()))
    }

    /// Appends [`Effect::LogError`].
    pub fn log_error(self, message: impl Into<String>) -> Self {
        self.push(Effect::LogError(message.into()))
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
