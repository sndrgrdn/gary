//! Pure-data plugin and host effects with capability gating and secret redaction.

use std::fmt;

use gary_types::{AudioScope, AwakeMode, CapabilityName, MediaCommand, PowerAction};

use crate::plugin::Never;
use crate::scalars::{Millis, NonNegF64, Percent, RequestId, Surface};

/// String wrapper whose [`fmt::Debug`] output is always redacted.
#[derive(Clone, PartialEq, Eq)]
pub struct RedactedString(String);

impl RedactedString {
    /// Wraps a sensitive value so accidental debug formatting cannot leak it.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Returns the inner string slice for passing directly to a host platform call.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for RedactedString {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for RedactedString {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl fmt::Debug for RedactedString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// Pure-data effect returned by `GaryPlugin::init` and `GaryPlugin::step`.
#[must_use]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect<T = Never> {
    SurfaceSummon(Surface),
    SurfaceHide(Surface),
    SurfaceToggle(Surface),
    TimerSet {
        key: T,
        delay: Millis,
    },
    TimerCancel(T),
    AudioSetVolume {
        volume: Percent,
        scope: AudioScope,
    },
    AudioSetMuted {
        muted: bool,
        scope: AudioScope,
    },
    AudioSetDefaultDevice {
        id: String,
        scope: AudioScope,
    },
    AudioLoadAirplay(RequestId),
    AudioSelectAirplay {
        id: RequestId,
        name: String,
    },
    BrightnessSet {
        level: Percent,
        display: Option<String>,
    },
    BluetoothSetPower(bool),
    BluetoothDiscover(bool),
    BluetoothConnect {
        id: RequestId,
        address: String,
    },
    BluetoothDisconnect {
        id: RequestId,
        address: String,
    },
    BluetoothPair {
        id: RequestId,
        address: String,
    },
    BluetoothRequestAccess,
    NowPlayingControl(MediaCommand),
    NowPlayingSeek(NonNegF64),
    WifiSetPower(bool),
    WifiScan(RequestId),
    WifiJoin {
        id: RequestId,
        ssid: String,
        password: Option<RedactedString>,
    },
    WifiForget {
        id: RequestId,
        ssid: String,
    },
    WifiRequestLocation,
    PowerSetAwake(AwakeMode),
    PowerExecute(PowerAction),
    LogInfo(String),
    LogWarn(String),
    LogError(String),
    ReloadConfig,
    WmSwitchWorkspace(String),
}

/// Host-facing effect produced by [`crate::Runtime`] with typed timer keys lowered to `u64` tokens.
pub type HostEffect = Effect<u64>;

pub(crate) enum TimerOp<T> {
    Set { key: T, delay: Millis },
    Cancel(T),
}

impl<T> Effect<T> {
    /// Returns the capability required to execute this effect, or `None` for core shell effects.
    #[must_use]
    pub const fn required_capability(&self) -> Option<CapabilityName> {
        match self {
            Self::SurfaceSummon(_)
            | Self::SurfaceHide(_)
            | Self::SurfaceToggle(_)
            | Self::TimerSet { .. }
            | Self::TimerCancel(_)
            | Self::LogInfo(_)
            | Self::LogWarn(_)
            | Self::LogError(_)
            | Self::ReloadConfig => None,
            Self::AudioSetVolume { .. }
            | Self::AudioSetMuted { .. }
            | Self::AudioSetDefaultDevice { .. }
            | Self::AudioLoadAirplay(_)
            | Self::AudioSelectAirplay { .. } => Some(CapabilityName::Audio),
            Self::BrightnessSet { .. } => Some(CapabilityName::Brightness),
            Self::BluetoothSetPower(_)
            | Self::BluetoothDiscover(_)
            | Self::BluetoothConnect { .. }
            | Self::BluetoothDisconnect { .. }
            | Self::BluetoothPair { .. }
            | Self::BluetoothRequestAccess => Some(CapabilityName::Bluetooth),
            Self::NowPlayingControl(_) | Self::NowPlayingSeek(_) => {
                Some(CapabilityName::NowPlaying)
            }
            Self::WifiSetPower(_)
            | Self::WifiScan(_)
            | Self::WifiJoin { .. }
            | Self::WifiForget { .. }
            | Self::WifiRequestLocation => Some(CapabilityName::WiFi),
            Self::PowerSetAwake(_) | Self::PowerExecute(_) => Some(CapabilityName::Power),
            Self::WmSwitchWorkspace(_) => Some(CapabilityName::Wm),
        }
    }

    /// Returns the target surface if this is a surface lifecycle effect.
    #[must_use]
    pub const fn target_surface(&self) -> Option<Surface> {
        match self {
            Self::SurfaceSummon(s) | Self::SurfaceHide(s) | Self::SurfaceToggle(s) => Some(*s),
            Self::TimerSet { .. }
            | Self::TimerCancel(_)
            | Self::AudioSetVolume { .. }
            | Self::AudioSetMuted { .. }
            | Self::AudioSetDefaultDevice { .. }
            | Self::AudioLoadAirplay(_)
            | Self::AudioSelectAirplay { .. }
            | Self::BrightnessSet { .. }
            | Self::BluetoothSetPower(_)
            | Self::BluetoothDiscover(_)
            | Self::BluetoothConnect { .. }
            | Self::BluetoothDisconnect { .. }
            | Self::BluetoothPair { .. }
            | Self::BluetoothRequestAccess
            | Self::NowPlayingControl(_)
            | Self::NowPlayingSeek(_)
            | Self::WifiSetPower(_)
            | Self::WifiScan(_)
            | Self::WifiJoin { .. }
            | Self::WifiForget { .. }
            | Self::WifiRequestLocation
            | Self::PowerSetAwake(_)
            | Self::PowerExecute(_)
            | Self::LogInfo(_)
            | Self::LogWarn(_)
            | Self::LogError(_)
            | Self::ReloadConfig
            | Self::WmSwitchWorkspace(_) => None,
        }
    }

    /// Returns the correlation [`RequestId`] for async effects.
    #[must_use]
    pub const fn async_request_id(&self) -> Option<RequestId> {
        match self {
            Self::AudioLoadAirplay(id)
            | Self::AudioSelectAirplay { id, .. }
            | Self::BluetoothConnect { id, .. }
            | Self::BluetoothDisconnect { id, .. }
            | Self::BluetoothPair { id, .. }
            | Self::WifiScan(id)
            | Self::WifiJoin { id, .. }
            | Self::WifiForget { id, .. } => Some(*id),
            Self::SurfaceSummon(_)
            | Self::SurfaceHide(_)
            | Self::SurfaceToggle(_)
            | Self::TimerSet { .. }
            | Self::TimerCancel(_)
            | Self::AudioSetVolume { .. }
            | Self::AudioSetMuted { .. }
            | Self::AudioSetDefaultDevice { .. }
            | Self::BrightnessSet { .. }
            | Self::BluetoothSetPower(_)
            | Self::BluetoothDiscover(_)
            | Self::BluetoothRequestAccess
            | Self::NowPlayingControl(_)
            | Self::NowPlayingSeek(_)
            | Self::WifiSetPower(_)
            | Self::WifiRequestLocation
            | Self::PowerSetAwake(_)
            | Self::PowerExecute(_)
            | Self::LogInfo(_)
            | Self::LogWarn(_)
            | Self::LogError(_)
            | Self::ReloadConfig
            | Self::WmSwitchWorkspace(_) => None,
        }
    }

    /// Transforms timer keys while keeping every other effect payload unchanged.
    pub fn map_timer<U>(self, f: impl FnOnce(T) -> U) -> Effect<U> {
        match self {
            Self::SurfaceSummon(s) => Effect::SurfaceSummon(s),
            Self::SurfaceHide(s) => Effect::SurfaceHide(s),
            Self::SurfaceToggle(s) => Effect::SurfaceToggle(s),
            Self::TimerSet { key, delay } => Effect::TimerSet { key: f(key), delay },
            Self::TimerCancel(key) => Effect::TimerCancel(f(key)),
            Self::AudioSetVolume { volume, scope } => Effect::AudioSetVolume { volume, scope },
            Self::AudioSetMuted { muted, scope } => Effect::AudioSetMuted { muted, scope },
            Self::AudioSetDefaultDevice { id, scope } => {
                Effect::AudioSetDefaultDevice { id, scope }
            }
            Self::AudioLoadAirplay(id) => Effect::AudioLoadAirplay(id),
            Self::AudioSelectAirplay { id, name } => Effect::AudioSelectAirplay { id, name },
            Self::BrightnessSet { level, display } => Effect::BrightnessSet { level, display },
            Self::BluetoothSetPower(b) => Effect::BluetoothSetPower(b),
            Self::BluetoothDiscover(b) => Effect::BluetoothDiscover(b),
            Self::BluetoothConnect { id, address } => Effect::BluetoothConnect { id, address },
            Self::BluetoothDisconnect { id, address } => {
                Effect::BluetoothDisconnect { id, address }
            }
            Self::BluetoothPair { id, address } => Effect::BluetoothPair { id, address },
            Self::BluetoothRequestAccess => Effect::BluetoothRequestAccess,
            Self::NowPlayingControl(c) => Effect::NowPlayingControl(c),
            Self::NowPlayingSeek(s) => Effect::NowPlayingSeek(s),
            Self::WifiSetPower(b) => Effect::WifiSetPower(b),
            Self::WifiScan(id) => Effect::WifiScan(id),
            Self::WifiJoin { id, ssid, password } => Effect::WifiJoin { id, ssid, password },
            Self::WifiForget { id, ssid } => Effect::WifiForget { id, ssid },
            Self::WifiRequestLocation => Effect::WifiRequestLocation,
            Self::PowerSetAwake(m) => Effect::PowerSetAwake(m),
            Self::PowerExecute(action) => Effect::PowerExecute(action),
            Self::LogInfo(m) => Effect::LogInfo(m),
            Self::LogWarn(m) => Effect::LogWarn(m),
            Self::LogError(m) => Effect::LogError(m),
            Self::ReloadConfig => Effect::ReloadConfig,
            Self::WmSwitchWorkspace(id) => Effect::WmSwitchWorkspace(id),
        }
    }

    pub(crate) fn split_timer(self) -> Result<Effect<u64>, TimerOp<T>> {
        match self {
            Self::SurfaceSummon(s) => Ok(Effect::SurfaceSummon(s)),
            Self::SurfaceHide(s) => Ok(Effect::SurfaceHide(s)),
            Self::SurfaceToggle(s) => Ok(Effect::SurfaceToggle(s)),
            Self::TimerSet { key, delay } => Err(TimerOp::Set { key, delay }),
            Self::TimerCancel(key) => Err(TimerOp::Cancel(key)),
            Self::AudioSetVolume { volume, scope } => Ok(Effect::AudioSetVolume { volume, scope }),
            Self::AudioSetMuted { muted, scope } => Ok(Effect::AudioSetMuted { muted, scope }),
            Self::AudioSetDefaultDevice { id, scope } => {
                Ok(Effect::AudioSetDefaultDevice { id, scope })
            }
            Self::AudioLoadAirplay(id) => Ok(Effect::AudioLoadAirplay(id)),
            Self::AudioSelectAirplay { id, name } => Ok(Effect::AudioSelectAirplay { id, name }),
            Self::BrightnessSet { level, display } => Ok(Effect::BrightnessSet { level, display }),
            Self::BluetoothSetPower(b) => Ok(Effect::BluetoothSetPower(b)),
            Self::BluetoothDiscover(b) => Ok(Effect::BluetoothDiscover(b)),
            Self::BluetoothConnect { id, address } => Ok(Effect::BluetoothConnect { id, address }),
            Self::BluetoothDisconnect { id, address } => {
                Ok(Effect::BluetoothDisconnect { id, address })
            }
            Self::BluetoothPair { id, address } => Ok(Effect::BluetoothPair { id, address }),
            Self::BluetoothRequestAccess => Ok(Effect::BluetoothRequestAccess),
            Self::NowPlayingControl(c) => Ok(Effect::NowPlayingControl(c)),
            Self::NowPlayingSeek(s) => Ok(Effect::NowPlayingSeek(s)),
            Self::WifiSetPower(b) => Ok(Effect::WifiSetPower(b)),
            Self::WifiScan(id) => Ok(Effect::WifiScan(id)),
            Self::WifiJoin { id, ssid, password } => Ok(Effect::WifiJoin { id, ssid, password }),
            Self::WifiForget { id, ssid } => Ok(Effect::WifiForget { id, ssid }),
            Self::WifiRequestLocation => Ok(Effect::WifiRequestLocation),
            Self::PowerSetAwake(m) => Ok(Effect::PowerSetAwake(m)),
            Self::PowerExecute(action) => Ok(Effect::PowerExecute(action)),
            Self::LogInfo(m) => Ok(Effect::LogInfo(m)),
            Self::LogWarn(m) => Ok(Effect::LogWarn(m)),
            Self::LogError(m) => Ok(Effect::LogError(m)),
            Self::ReloadConfig => Ok(Effect::ReloadConfig),
            Self::WmSwitchWorkspace(id) => Ok(Effect::WmSwitchWorkspace(id)),
        }
    }
}
