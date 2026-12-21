//! Pure-data plugin and host effects with capability gating and secret redaction.

use std::fmt;

use gary_types::{AudioScope, AwakeMode, CapabilityName, MediaCommand, PowerAction};

use crate::plugin::Never;
use crate::scalars::{Millis, NonNegF64, Percent, RequestId, Surface};

/// Single pure-data effect returned by `GaryPlugin::init` and `GaryPlugin::step`.
#[must_use]
#[derive(Clone, PartialEq, Eq)]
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
        password: Option<String>,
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
}

/// Host-facing effect produced by [`crate::Runtime`] with typed timer keys lowered to `u64` tokens.
#[must_use]
#[derive(Clone, PartialEq, Eq)]
pub enum HostEffect {
    SurfaceSummon(Surface),
    SurfaceHide(Surface),
    SurfaceToggle(Surface),
    TimerSet {
        token: u64,
        delay: Millis,
    },
    TimerCancel(u64),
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
        password: Option<String>,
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
}

fn fmt_wifi_join(
    f: &mut fmt::Formatter<'_>,
    id: RequestId,
    ssid: &str,
    password: &Option<String>,
) -> fmt::Result {
    f.debug_struct("WifiJoin")
        .field("id", &id)
        .field("ssid", &ssid)
        .field("password", &password.as_ref().map(|_| "<redacted>"))
        .finish()
}

macro_rules! impl_effect_methods {
    ($($ty:ident $(<$gen:ident : fmt::Debug>)? => $timer_set:ident, $timer_field:ident, $timer_cancel:ident;)*) => {
        $(
            impl $(<$gen>)? $ty $(<$gen>)? {
                /// Returns the capability required to execute this effect, or `None` for core shell effects.
                #[must_use]
                pub const fn required_capability(&self) -> Option<CapabilityName> {
                    match self {
                        Self::SurfaceSummon(_)
                        | Self::SurfaceHide(_)
                        | Self::SurfaceToggle(_)
                        | Self::$timer_set { .. }
                        | Self::$timer_cancel(_)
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
                        Self::PowerSetAwake(_) | Self::PowerExecute(_) => {
                            Some(CapabilityName::Power)
                        }
                    }
                }

                /// Returns the target surface if this is a surface lifecycle effect.
                #[must_use]
                pub const fn target_surface(&self) -> Option<Surface> {
                    match self {
                        Self::SurfaceSummon(s) | Self::SurfaceHide(s) | Self::SurfaceToggle(s) => {
                            Some(*s)
                        }
                        Self::$timer_set { .. }
                        | Self::$timer_cancel(_)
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
                        | Self::ReloadConfig => None,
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
                        | Self::$timer_set { .. }
                        | Self::$timer_cancel(_)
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
                        | Self::ReloadConfig => None,
                    }
                }
            }

            impl $(<$gen: fmt::Debug>)? fmt::Debug for $ty $(<$gen>)? {
                fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    match self {
                        Self::SurfaceSummon(s) => f.debug_tuple("SurfaceSummon").field(s).finish(),
                        Self::SurfaceHide(s) => f.debug_tuple("SurfaceHide").field(s).finish(),
                        Self::SurfaceToggle(s) => f.debug_tuple("SurfaceToggle").field(s).finish(),
                        Self::$timer_set { $timer_field, delay } => f
                            .debug_struct("TimerSet")
                            .field(stringify!($timer_field), $timer_field)
                            .field("delay", delay)
                            .finish(),
                        Self::$timer_cancel(t) => f.debug_tuple("TimerCancel").field(t).finish(),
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
                        Self::AudioLoadAirplay(id) => {
                            f.debug_tuple("AudioLoadAirplay").field(id).finish()
                        }
                        Self::AudioSelectAirplay { id, name } => f
                            .debug_struct("AudioSelectAirplay")
                            .field("id", id)
                            .field("name", name)
                            .finish(),
                        Self::BrightnessSet { level, display } => f
                            .debug_struct("BrightnessSet")
                            .field("level", level)
                            .field("display", display)
                            .finish(),
                        Self::BluetoothSetPower(b) => {
                            f.debug_tuple("BluetoothSetPower").field(b).finish()
                        }
                        Self::BluetoothDiscover(b) => {
                            f.debug_tuple("BluetoothDiscover").field(b).finish()
                        }
                        Self::BluetoothConnect { id, address } => f
                            .debug_struct("BluetoothConnect")
                            .field("id", id)
                            .field("address", address)
                            .finish(),
                        Self::BluetoothDisconnect { id, address } => f
                            .debug_struct("BluetoothDisconnect")
                            .field("id", id)
                            .field("address", address)
                            .finish(),
                        Self::BluetoothPair { id, address } => f
                            .debug_struct("BluetoothPair")
                            .field("id", id)
                            .field("address", address)
                            .finish(),
                        Self::BluetoothRequestAccess => f.write_str("BluetoothRequestAccess"),
                        Self::NowPlayingControl(c) => {
                            f.debug_tuple("NowPlayingControl").field(c).finish()
                        }
                        Self::NowPlayingSeek(s) => {
                            f.debug_tuple("NowPlayingSeek").field(s).finish()
                        }
                        Self::WifiSetPower(b) => f.debug_tuple("WifiSetPower").field(b).finish(),
                        Self::WifiScan(id) => f.debug_tuple("WifiScan").field(id).finish(),
                        Self::WifiJoin { id, ssid, password } => {
                            fmt_wifi_join(f, *id, ssid, password)
                        }
                        Self::WifiForget { id, ssid } => f
                            .debug_struct("WifiForget")
                            .field("id", id)
                            .field("ssid", ssid)
                            .finish(),
                        Self::WifiRequestLocation => f.write_str("WifiRequestLocation"),
                        Self::PowerSetAwake(m) => f.debug_tuple("PowerSetAwake").field(m).finish(),
                        Self::PowerExecute(action) => {
                            f.debug_tuple("PowerExecute").field(action).finish()
                        }
                        Self::LogInfo(m) => f.debug_tuple("LogInfo").field(m).finish(),
                        Self::LogWarn(m) => f.debug_tuple("LogWarn").field(m).finish(),
                        Self::LogError(m) => f.debug_tuple("LogError").field(m).finish(),
                        Self::ReloadConfig => f.write_str("ReloadConfig"),
                    }
                }
            }
        )*
    };
}

impl_effect_methods! {
    Effect<T: fmt::Debug> => TimerSet, key, TimerCancel;
    HostEffect => TimerSet, token, TimerCancel;
}
