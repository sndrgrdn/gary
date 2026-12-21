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

/// System power source reported by the battery topic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerSource {
    Ac,
    Battery,
}

/// Battery charge state when a battery is present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryCell {
    /// Normalized charge level (`0.0..=1.0`).
    pub percent: Percent,
    pub source: PowerSource,
    pub charging: bool,
}

/// Latest battery topic snapshot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BatterySnapshot {
    #[default]
    Absent,
    Present(BatteryCell),
}

/// Active Focus / Do Not Disturb mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FocusMode {
    Inactive,
    Active(String),
}

/// Latest Focus topic snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FocusSnapshot {
    #[default]
    Unavailable,
    Available(FocusMode),
}

pub(crate) fn opt_f64_eq(a: Option<f64>, b: Option<f64>) -> bool {
    a.map(f64::to_bits) == b.map(f64::to_bits)
}

/// Currently playing media track metadata.
#[derive(Clone, Debug)]
pub struct NowPlayingTrack {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub playing: bool,
    pub elapsed_secs: Option<f64>,
    pub duration_secs: Option<f64>,
    pub has_artwork: bool,
}

impl PartialEq for NowPlayingTrack {
    fn eq(&self, other: &Self) -> bool {
        self.title == other.title
            && self.artist == other.artist
            && self.album == other.album
            && self.playing == other.playing
            && opt_f64_eq(self.elapsed_secs, other.elapsed_secs)
            && opt_f64_eq(self.duration_secs, other.duration_secs)
            && self.has_artwork == other.has_artwork
    }
}

impl Eq for NowPlayingTrack {}

/// Media transport command sent to the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NowPlayingCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
}

/// Latest Now Playing topic snapshot (`None` when nothing is playing).
pub type NowPlayingSnapshot = Option<NowPlayingTrack>;

/// macOS Location Services permission affecting Wi-Fi SSID visibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocationPermission {
    NotDetermined,
    Denied,
    Restricted,
    Allowed,
}

/// Wi-Fi network discovered during scanning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    pub bssid: Option<String>,
    pub rssi_dbm: i32,
    pub noise_dbm: i32,
    pub channel: Option<i32>,
    pub secure: bool,
    pub known: bool,
}

/// Active Wi-Fi association details.
#[derive(Clone, Debug)]
pub struct WifiConnection {
    pub ssid: Option<String>,
    pub rssi_dbm: Option<i32>,
    pub transmit_rate_mbps: Option<f64>,
}

impl PartialEq for WifiConnection {
    fn eq(&self, other: &Self) -> bool {
        self.ssid == other.ssid
            && self.rssi_dbm == other.rssi_dbm
            && opt_f64_eq(self.transmit_rate_mbps, other.transmit_rate_mbps)
    }
}

impl Eq for WifiConnection {}

/// Algebraic Wi-Fi radio state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WifiRadioState {
    Unavailable,
    Off,
    Disconnected,
    Connected(WifiConnection),
}

/// Latest Wi-Fi topic snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiSnapshot {
    pub radio: WifiRadioState,
    pub location: LocationPermission,
    pub interface_name: Option<String>,
}

impl Default for WifiSnapshot {
    fn default() -> Self {
        Self {
            radio: WifiRadioState::Unavailable,
            location: LocationPermission::NotDetermined,
            interface_name: None,
        }
    }
}

/// System stay-awake assertion mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AwakeMode {
    #[default]
    Off,
    System,
    Display,
}

/// Host power management action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Sleep,
    Lock,
    Restart,
    ShutDown,
    LogOut,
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
    Battery(BatterySnapshot),
    Focus(FocusSnapshot),
    NowPlaying(NowPlayingSnapshot),
    Wifi(WifiSnapshot),
    WifiScan(Result<Vec<WifiNetwork>, String>),
    PowerAwake(AwakeMode),
}

/// Cached latest snapshots of all subscribed host topics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Topics {
    pub clock: Option<ClockSnapshot>,
    pub audio: Option<AudioSnapshot>,
    pub brightness: Option<BrightnessSnapshot>,
    pub bluetooth: Option<BluetoothSnapshot>,
    pub battery: Option<BatterySnapshot>,
    pub focus: Option<FocusSnapshot>,
    pub now_playing: Option<NowPlayingSnapshot>,
    pub wifi: Option<WifiSnapshot>,
    pub power_awake: Option<AwakeMode>,
}

impl Topics {
    pub fn apply(&mut self, update: TopicUpdate) {
        match update {
            TopicUpdate::Clock(snapshot) => self.clock = Some(snapshot),
            TopicUpdate::Audio(snapshot) => self.audio = Some(snapshot),
            TopicUpdate::Brightness(snapshot) => self.brightness = Some(snapshot),
            TopicUpdate::Bluetooth(snapshot) => self.bluetooth = Some(snapshot),
            TopicUpdate::Battery(snapshot) => self.battery = Some(snapshot),
            TopicUpdate::Focus(snapshot) => self.focus = Some(snapshot),
            TopicUpdate::NowPlaying(snapshot) => self.now_playing = Some(snapshot),
            TopicUpdate::Wifi(snapshot) => self.wifi = Some(snapshot),
            TopicUpdate::WifiScan(_) => {}
            TopicUpdate::PowerAwake(mode) => self.power_awake = Some(mode),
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
    pub fn primary_display(&self) -> Option<&DisplayLevel> {
        let displays = &self.brightness.as_ref()?.displays;
        displays
            .iter()
            .find(|d| d.builtin && d.brightness.is_some())
            .or_else(|| displays.iter().find(|d| d.brightness.is_some()))
    }
}
