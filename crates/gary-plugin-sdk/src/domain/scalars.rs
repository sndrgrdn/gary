//! Refined scalar types, typography/layout tokens, and audio level algebra.

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::num::NonZeroU64;

/// Finite normalized scalar guaranteed to stay within `0.0..=1.0`.
#[derive(Clone, Copy, Debug)]
pub struct Percent(f32);

impl Percent {
    /// Minimum normalized value (`0.0`).
    pub const ZERO: Self = Self(0.0);
    /// Maximum normalized value (`1.0`).
    pub const FULL: Self = Self(1.0);

    /// Constructs a [`Percent`] when `raw` is finite and within `0.0..=1.0`.
    #[must_use]
    pub fn new(raw: f32) -> Option<Self> {
        if !raw.is_finite() || !(0.0..=1.0).contains(&raw) {
            return None;
        }
        let normalized = if raw == 0.0 { 0.0 } else { raw };
        Some(Self(normalized))
    }

    /// Clamps `raw` into `0.0..=1.0`, mapping non-finite values to [`Percent::ZERO`].
    #[must_use]
    pub fn clamped(raw: f32) -> Self {
        if !raw.is_finite() {
            return Self::ZERO;
        }
        let c = raw.clamp(0.0, 1.0);
        let normalized = if c == 0.0 { 0.0 } else { c };
        Self(normalized)
    }

    /// Returns the underlying `f32` in `0.0..=1.0`.
    #[must_use]
    pub const fn value(self) -> f32 {
        self.0
    }

    /// Adds `delta` and clamps the result into `0.0..=1.0`.
    #[must_use]
    pub fn step(self, delta: f32) -> Self {
        Self::clamped(self.0 + delta)
    }

    /// Formats the percentage as a rounded integer with a trailing `%`.
    #[must_use]
    pub fn pct(self) -> String {
        self.to_string()
    }
}

impl Default for Percent {
    fn default() -> Self {
        Self::ZERO
    }
}

impl PartialEq for Percent {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for Percent {}

impl Hash for Percent {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.to_bits().hash(state);
    }
}

impl PartialOrd for Percent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Percent {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

impl fmt::Display for Percent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}%", (self.0 * 100.0).round() as u32)
    }
}

/// Finite non-negative `f64` scalar with `-0.0` normalized to `0.0`.
#[derive(Clone, Copy, Debug)]
pub struct NonNegF64(f64);

impl NonNegF64 {
    /// Canonical zero value (`0.0`).
    pub const ZERO: Self = Self(0.0);

    /// Constructs a [`NonNegF64`] when `raw` is finite and `>= 0.0`.
    #[must_use]
    pub fn new(raw: f64) -> Option<Self> {
        if !raw.is_finite() || raw < 0.0 {
            return None;
        }
        let normalized = if raw == 0.0 { 0.0 } else { raw };
        Some(Self(normalized))
    }

    /// Clamps `raw` to finite `>= 0.0`, mapping non-finite or negative values to [`NonNegF64::ZERO`].
    #[must_use]
    pub fn clamped(raw: f64) -> Self {
        if !raw.is_finite() || raw <= 0.0 {
            return Self::ZERO;
        }
        Self(raw)
    }

    /// Returns the underlying finite non-negative `f64`.
    #[must_use]
    pub const fn value(self) -> f64 {
        self.0
    }
}

impl Default for NonNegF64 {
    fn default() -> Self {
        Self::ZERO
    }
}

impl PartialEq for NonNegF64 {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for NonNegF64 {}

impl Hash for NonNegF64 {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.to_bits().hash(state);
    }
}

impl PartialOrd for NonNegF64 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for NonNegF64 {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// Strictly positive duration in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Millis(u64);

impl Millis {
    /// Constructs a [`Millis`] when `raw > 0`.
    #[must_use]
    pub const fn new(raw: u64) -> Option<Self> {
        if raw == 0 { None } else { Some(Self(raw)) }
    }

    /// Clamps `0` up to `1` millisecond.
    #[must_use]
    pub const fn from_clamped(raw: u64) -> Self {
        if raw == 0 { Self(1) } else { Self(raw) }
    }

    /// Returns the underlying duration in milliseconds.
    #[must_use]
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// Non-zero monotonic token identifying a scheduled host timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimerToken(NonZeroU64);

impl TimerToken {
    /// Constructs a [`TimerToken`] when `raw > 0`.
    #[must_use]
    pub const fn new(raw: u64) -> Option<Self> {
        match NonZeroU64::new(raw) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    /// Wraps an already non-zero `u64`.
    #[must_use]
    pub const fn from_non_zero(raw: NonZeroU64) -> Self {
        Self(raw)
    }

    /// Returns the underlying non-zero token identifier.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

impl fmt::Display for TimerToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Semantic color token resolved by the host theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Fg,
    FgSecondary,
    FgMuted,
    FgFaint,
    Accent,
    Good,
    Warn,
    Bad,
}

/// Font weight token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Medium,
    Semibold,
}

/// Cross-axis or text alignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

/// Main-axis distribution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Justify {
    Start,
    Center,
    End,
    Between,
}

/// Checked icon token supported by the host renderer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    SpeakerSlash,
    SpeakerWave1,
    SpeakerWave2,
    SpeakerWave3,
    Headphones,
    AirplayAudio,
    BluetoothWave,
    Display,
    Iphone,
    Mic,
    HifiSpeaker,
    Checkmark,
    SunMax,
    SunMin,
    Clock,
    Wifi,
    BatteryFull,
    Warning,
    Settings,
    AntennaSlash,
    Keyboard,
    Mouse,
    Watch,
    Ipad,
    LockShield,
    WifiSlash,
    WifiWarning,
    Refresh,
    MusicNote,
    Play,
    Pause,
    Forward,
    Backward,
    Battery75,
    Battery50,
    Battery25,
    Battery0,
    BatteryCharging,
    Bolt,
    Moon,
    CupSaucer,
    Lock,
    Power,
    RotateCcw,
}

/// Audio direction scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Output,
    Input,
}

/// Audio hardware transport classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    BuiltIn,
    Bluetooth,
    Airplay,
    Hdmi,
    DisplayPort,
    Continuity,
    Usb,
    Aggregate,
    VirtualDevice,
    Other,
}

/// Audio hardware device category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Speaker,
    Headphones,
    Microphone,
    Display,
    Other,
}

/// Algebraic audio device level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Unavailable,
    Muted(Percent),
    Active(Percent),
}

impl Level {
    /// Returns `true` when audio is unavailable, muted, or effectively silent.
    #[must_use]
    pub fn is_muted(self) -> bool {
        match self {
            Self::Unavailable | Self::Muted(_) => true,
            Self::Active(v) => v.value() <= 0.005,
        }
    }

    /// Returns the audible level, or [`Percent::ZERO`] when muted or unavailable.
    #[must_use]
    pub const fn value(self) -> Percent {
        match self {
            Self::Unavailable | Self::Muted(_) => Percent::ZERO,
            Self::Active(v) => v,
        }
    }

    /// Returns the stored device volume regardless of mute state, or `None` when unavailable.
    #[must_use]
    pub const fn raw_percent(self) -> Option<Percent> {
        match self {
            Self::Unavailable => None,
            Self::Muted(v) | Self::Active(v) => Some(v),
        }
    }

    /// Formats a human-readable level readout.
    #[must_use]
    pub fn readout(self) -> String {
        match self {
            Self::Unavailable => "—".to_owned(),
            Self::Muted(_) => "Muted".to_owned(),
            Self::Active(v) => v.pct(),
        }
    }
}
