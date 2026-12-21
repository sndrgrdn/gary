//! Pure domain types and refined scalars matching `gary:plugin@0.2.0`.

use std::fmt;

/// Finite normalized scalar guaranteed to stay within `0.0..=1.0`.
#[derive(Clone, Copy, Debug)]
pub struct Percent(f32);

impl Percent {
    pub const ZERO: Self = Self(0.0);
    pub const FULL: Self = Self(1.0);

    #[must_use]
    pub fn new(raw: f32) -> Option<Self> {
        if !raw.is_finite() || !(0.0..=1.0).contains(&raw) {
            return None;
        }
        let normalized = if raw == 0.0 { 0.0 } else { raw };
        Some(Self(normalized))
    }

    #[must_use]
    pub fn clamped(raw: f32) -> Self {
        if !raw.is_finite() {
            return Self::ZERO;
        }
        let c = raw.clamp(0.0, 1.0);
        let normalized = if c == 0.0 { 0.0 } else { c };
        Self(normalized)
    }

    #[must_use]
    pub const fn value(self) -> f32 {
        self.0
    }

    #[must_use]
    pub fn step(self, delta: f32) -> Self {
        Self::clamped(self.0 + delta)
    }

    #[must_use]
    pub fn pct(self) -> String {
        let rounded = (self.0 * 100.0).round();
        format!("{rounded:.0}%")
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

impl PartialOrd for Percent {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Percent {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

impl fmt::Display for Percent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}%", (self.0 * 100.0).round() as u32)
    }
}

/// Strictly positive duration in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Millis(u64);

impl Millis {
    #[must_use]
    pub const fn new(raw: u64) -> Option<Self> {
        if raw == 0 { None } else { Some(Self(raw)) }
    }

    #[must_use]
    pub const fn from_clamped(raw: u64) -> Self {
        if raw == 0 { Self(1) } else { Self(raw) }
    }

    #[must_use]
    pub const fn value(self) -> u64 {
        self.0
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
    #[must_use]
    pub fn is_muted(self) -> bool {
        match self {
            Self::Unavailable | Self::Muted(_) => true,
            Self::Active(v) => v.value() <= 0.005,
        }
    }

    #[must_use]
    pub const fn value(self) -> Percent {
        match self {
            Self::Unavailable | Self::Muted(_) => Percent::ZERO,
            Self::Active(v) => v,
        }
    }

    #[must_use]
    pub const fn raw_percent(self) -> Option<Percent> {
        match self {
            Self::Unavailable => None,
            Self::Muted(v) | Self::Active(v) => Some(v),
        }
    }

    #[must_use]
    pub fn readout(self) -> String {
        match self {
            Self::Unavailable => "—".to_owned(),
            Self::Muted(_) => "Muted".to_owned(),
            Self::Active(v) => v.pct(),
        }
    }
}

/// Summary of one audio device endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceSummary {
    pub id: String,
    pub name: String,
    pub transport: Transport,
    pub kind: DeviceKind,
    pub output: bool,
    pub input: bool,
}

/// State of the active default output or input audio device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceState {
    pub id: String,
    pub name: String,
    pub transport: Transport,
    pub kind: DeviceKind,
    pub level: Level,
}

/// Available AirPlay audio output target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AirplayTarget {
    pub name: String,
    pub selected: bool,
}

/// Latest audio topic snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioSnapshot {
    pub devices: Vec<DeviceSummary>,
    pub output: Option<DeviceState>,
    pub input: Option<DeviceState>,
}

/// Latest clock topic snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClockSnapshot {
    pub unix: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub text: String,
    pub formatted: String,
}

/// Brightness state for one display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayLevel {
    pub id: String,
    pub builtin: bool,
    pub brightness: Option<Percent>,
    pub control: Option<String>,
}

/// Latest brightness topic snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrightnessSnapshot {
    pub displays: Vec<DisplayLevel>,
}

/// Paired Bluetooth device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BluetoothDevice {
    pub address: String,
    pub name: Option<String>,
    pub connected: bool,
    pub battery: Option<u8>,
}

/// Nearby Bluetooth device discovered during scanning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BluetoothNearby {
    pub address: String,
    pub name: Option<String>,
}

/// Latest Bluetooth topic snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BluetoothSnapshot {
    pub available: bool,
    pub permission: String,
    pub power: Option<bool>,
    pub devices: Vec<BluetoothDevice>,
    pub nearby: Vec<BluetoothNearby>,
}

/// Active keyboard modifiers on a media key event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub option: bool,
    pub command: bool,
}

/// Intercepted hardware media key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKey {
    VolumeUp,
    VolumeDown,
    Mute,
    BrightnessUp,
    BrightnessDown,
}

/// Hardware media key press or release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaKeyEvent {
    pub key: MediaKey,
    pub down: bool,
    pub modifiers: Modifiers,
}

/// Host surface lifecycle notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SurfaceEvent {
    Opened(String),
    Closed(String),
}

/// Typed host topic push delivered to a plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TopicUpdate {
    Clock(ClockSnapshot),
    Audio(AudioSnapshot),
    Brightness(BrightnessSnapshot),
    Bluetooth(BluetoothSnapshot),
}

/// Cached latest snapshots of all subscribed host topics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Topics {
    pub clock: Option<ClockSnapshot>,
    pub audio: Option<AudioSnapshot>,
    pub brightness: Option<BrightnessSnapshot>,
    pub bluetooth: Option<BluetoothSnapshot>,
}

impl Topics {
    pub fn apply(&mut self, update: TopicUpdate) {
        match update {
            TopicUpdate::Clock(snapshot) => self.clock = Some(snapshot),
            TopicUpdate::Audio(snapshot) => self.audio = Some(snapshot),
            TopicUpdate::Brightness(snapshot) => self.brightness = Some(snapshot),
            TopicUpdate::Bluetooth(snapshot) => self.bluetooth = Some(snapshot),
        }
    }

    #[must_use]
    pub fn audio_output(&self) -> Option<&DeviceState> {
        self.audio.as_ref()?.output.as_ref()
    }

    #[must_use]
    pub fn audio_input(&self) -> Option<&DeviceState> {
        self.audio.as_ref()?.input.as_ref()
    }

    #[must_use]
    pub fn audio_devices(&self) -> &[DeviceSummary] {
        self.audio.as_ref().map_or(&[], |a| a.devices.as_slice())
    }

    #[must_use]
    pub fn clock_formatted(&self) -> Option<&str> {
        self.clock.as_ref().map(|c| c.formatted.as_str())
    }

    #[must_use]
    pub fn primary_display(&self) -> Option<&DisplayLevel> {
        let displays = &self.brightness.as_ref()?.displays;
        displays
            .iter()
            .find(|d| d.builtin)
            .or_else(|| displays.first())
    }
}
