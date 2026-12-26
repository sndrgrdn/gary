//! Core SDK scalar types, surfaces, icons, and layout enums.

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::num::NonZeroU64;

/// Finite normalized percentage in `0.0..=1.0` with canonical `-0.0` normalization.
#[derive(Clone, Copy, Debug, Default)]
pub struct Percent(f32);

impl Percent {
    pub const ZERO: Self = Self(0.0);
    pub const ONE: Self = Self(1.0);

    /// Wraps `raw` when it is finite and within `0.0..=1.0`.
    #[must_use]
    pub const fn new(raw: f32) -> Option<Self> {
        if raw.is_finite() && raw >= 0.0 && raw <= 1.0 {
            Some(Self(if raw == 0.0 { 0.0 } else { raw }))
        } else {
            None
        }
    }

    /// Clamps any float (including `NaN` and infinities) into `0.0..=1.0`.
    #[must_use]
    pub const fn clamped(raw: f32) -> Self {
        if !raw.is_finite() || raw <= 0.0 {
            Self::ZERO
        } else if raw >= 1.0 {
            Self::ONE
        } else {
            Self(raw)
        }
    }

    /// Returns the underlying normalized value in `0.0..=1.0`.
    #[must_use]
    pub const fn value(self) -> f32 {
        self.0
    }

    /// Adds `delta` and clamps the result into `0.0..=1.0`.
    #[must_use]
    pub const fn step(self, delta: f32) -> Self {
        Self::clamped(self.0 + delta)
    }

    /// Formats the percentage as a rounded integer label (for example `"42%"`).
    #[must_use]
    pub fn pct(self) -> String {
        format!("{}%", (self.0 * 100.0).round() as u32)
    }
}

impl PartialEq for Percent {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for Percent {}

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

impl Hash for Percent {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.to_bits().hash(state);
    }
}

impl fmt::Display for Percent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}%", (self.0 * 100.0).round() as u32)
    }
}

/// Strictly positive timer duration in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Millis(NonZeroU64);

impl Millis {
    /// Returns `Some(Millis)` when `raw > 0`.
    #[must_use]
    pub const fn new(raw: u64) -> Option<Self> {
        match NonZeroU64::new(raw) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    /// Clamps `0` up to `1` millisecond.
    #[must_use]
    pub const fn from_clamped(raw: u64) -> Self {
        match NonZeroU64::new(raw) {
            Some(v) => Self(v),
            None => Self(NonZeroU64::MIN),
        }
    }

    /// Returns the duration in milliseconds.
    #[must_use]
    pub const fn value(self) -> u64 {
        self.0.get()
    }
}

impl fmt::Display for Millis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}ms", self.0)
    }
}

/// Finite non-negative `f64` with canonical `-0.0` normalization.
#[derive(Clone, Copy, Debug, Default)]
pub struct NonNegF64(f64);

impl NonNegF64 {
    pub const ZERO: Self = Self(0.0);

    /// Wraps `raw` when finite and `>= 0.0`.
    #[must_use]
    pub const fn new(raw: f64) -> Option<Self> {
        if raw.is_finite() && raw >= 0.0 {
            Some(Self(if raw == 0.0 { 0.0 } else { raw }))
        } else {
            None
        }
    }

    /// Clamps `NaN` and negative values to `0.0`, preserving finite non-negative values.
    #[must_use]
    pub const fn clamped(raw: f64) -> Self {
        if !raw.is_finite() || raw <= 0.0 {
            Self::ZERO
        } else {
            Self(raw)
        }
    }

    /// Returns the underlying finite non-negative value.
    #[must_use]
    pub const fn value(self) -> f64 {
        self.0
    }
}

impl PartialEq for NonNegF64 {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for NonNegF64 {}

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

impl Hash for NonNegF64 {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.to_bits().hash(state);
    }
}

/// Correlation identifier pairing an async plugin effect with its completion input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RequestId(pub u64);

impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "req#{}", self.0)
    }
}

/// Surface role rendered by a plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Surface {
    MenuBarItem,
    Panel,
    Osd,
}

impl Surface {
    /// Every supported plugin surface in declaration order.
    pub const ALL: [Self; 3] = [Self::MenuBarItem, Self::Panel, Self::Osd];

    /// Wire name for this surface (`"bar"`, `"main"`, or `"osd"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MenuBarItem => "bar",
            Self::Panel => "main",
            Self::Osd => "osd",
        }
    }

    /// Parses `"bar"`, `"main"`, `"panel"`, or `"osd"` into a [`Surface`].
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "bar" => Some(Self::MenuBarItem),
            "main" | "panel" => Some(Self::Panel),
            "osd" => Some(Self::Osd),
            _ => None,
        }
    }

    pub(crate) const fn action_base(self) -> u32 {
        match self {
            Self::MenuBarItem => 0,
            Self::Panel => 1_000_000,
            Self::Osd => 2_000_000,
        }
    }
}

impl fmt::Display for Surface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Allowed user-presence shapes for a compiled-in plugin (`RFC-0201.3`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginPresence {
    MenuBarItem,
    MenuBarItemWithPanel,
    Osd,
}

impl PluginPresence {
    /// Returns the surfaces exposed by this presence.
    #[must_use]
    pub const fn surfaces(self) -> &'static [Surface] {
        match self {
            Self::MenuBarItem => &[Surface::MenuBarItem],
            Self::MenuBarItemWithPanel => &[Surface::MenuBarItem, Surface::Panel],
            Self::Osd => &[Surface::Osd],
        }
    }
}

/// Host surface visibility transition delivered to a plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SurfaceEvent {
    Opened(Surface),
    Closed(Surface),
}

/// Typed vector icon identifier lowered by `gary-shell::ui_lower::icons`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
    SunMax,
    SunMin,
    Clock,
    Wifi,
    BatteryFull,
    LockShield,
    WifiSlash,
    WifiWarning,
    Refresh,
    MusicNote,
    Play,
    Pause,
    Forward,
    Backward,
    ChevronLeft,
    ChevronRight,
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
    Cat,
    Dot,
    Cloud,
    CloudSun,
    CloudRain,
    CloudSnow,
    CloudBolt,
    CloudFog,
    X,
    Gauge0,
    Gauge33,
    Gauge50,
    Gauge67,
    Gauge100,
    SlidersHorizontal,
}

/// Semantic color tone resolved against the active Gary theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

/// Font weight for text labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular,
    Medium,
    Semibold,
}

/// Cross-axis or text horizontal alignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Align {
    Start,
    Center,
    End,
}

/// Main-axis flex distribution.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Justify {
    Start,
    Center,
    End,
    Between,
}
