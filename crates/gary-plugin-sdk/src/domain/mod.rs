//! Pure domain types and refined scalars matching `gary:plugin@0.2.0`.

mod scalars;

pub use scalars::{
    Align, DeviceKind, Icon, Justify, Level, Millis, NonNegF64, Percent, Scope, TimerToken, Tone,
    Transport, Weight,
};

use crate::plugin::InvariantViolation;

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

/// macOS Bluetooth TCC authorization state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BluetoothPermission {
    #[default]
    Unknown,
    Denied,
    Restricted,
    Allowed,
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

/// Paired and nearby Bluetooth devices visible while the adapter is powered on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BluetoothPowered {
    pub devices: Vec<BluetoothDevice>,
    pub nearby: Vec<BluetoothNearby>,
}

/// Algebraic Bluetooth radio state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum BluetoothRadioState {
    #[default]
    Unavailable,
    Off,
    On(BluetoothPowered),
}

/// Latest Bluetooth topic snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BluetoothSnapshot {
    pub radio: BluetoothRadioState,
    pub permission: BluetoothPermission,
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

/// Currently playing media track metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NowPlayingTrack {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub playing: bool,
    pub elapsed_secs: Option<NonNegF64>,
    pub duration_secs: Option<NonNegF64>,
    pub has_artwork: bool,
}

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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiConnection {
    pub ssid: Option<String>,
    pub rssi_dbm: Option<i32>,
    pub transmit_rate_mbps: Option<NonNegF64>,
}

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
    AirplayTargets(Result<Vec<AirplayTarget>, String>),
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

fn check_percent(name: &str, p: Percent) -> Result<(), InvariantViolation> {
    let v = p.value();
    if !v.is_finite() || !(0.0..=1.0).contains(&v) {
        return Err(InvariantViolation(format!(
            "{name} must be finite within 0.0..=1.0, got {v}"
        )));
    }
    Ok(())
}

pub(crate) fn check_non_neg_f64(name: &str, n: NonNegF64) -> Result<(), InvariantViolation> {
    let v = n.value();
    if !v.is_finite() || v < 0.0 {
        return Err(InvariantViolation(format!(
            "{name} must be finite and >= 0.0, got {v}"
        )));
    }
    Ok(())
}

impl Topics {
    /// Applies an incoming host [`TopicUpdate`] to the cached topic snapshots.
    pub fn apply(&mut self, update: TopicUpdate) {
        match update {
            TopicUpdate::Clock(snapshot) => self.clock = Some(snapshot),
            TopicUpdate::Audio(snapshot) => self.audio = Some(snapshot),
            TopicUpdate::AirplayTargets(_) => {}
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

    /// Verifies that all cached floating-point topic fields are finite and non-negative.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        if let Some(audio) = &self.audio {
            for (name, dev) in [
                ("audio.output.level", audio.output.as_ref()),
                ("audio.input.level", audio.input.as_ref()),
            ] {
                if let Some(p) = dev.and_then(|d| d.level.raw_percent()) {
                    check_percent(name, p)?;
                }
            }
        }
        if let Some(brightness) = &self.brightness {
            for d in &brightness.displays {
                if let Some(p) = d.brightness {
                    check_percent("brightness.display.brightness", p)?;
                }
            }
        }
        if let Some(BatterySnapshot::Present(cell)) = self.battery {
            check_percent("battery.cell.percent", cell.percent)?;
        }
        if let Some(Some(track)) = &self.now_playing {
            if let Some(elapsed) = track.elapsed_secs {
                check_non_neg_f64("now_playing.elapsed_secs", elapsed)?;
            }
            if let Some(duration) = track.duration_secs {
                check_non_neg_f64("now_playing.duration_secs", duration)?;
            }
        }
        if let Some(wifi) = &self.wifi
            && let WifiRadioState::Connected(conn) = &wifi.radio
            && let Some(rate) = conn.transmit_rate_mbps
        {
            check_non_neg_f64("wifi.transmit_rate_mbps", rate)?;
        }
        Ok(())
    }

    /// Returns the default audio output device state, if known.
    #[must_use]
    pub fn audio_output(&self) -> Option<&DeviceState> {
        self.audio.as_ref()?.output.as_ref()
    }

    /// Returns the default audio input device state, if known.
    #[must_use]
    pub fn audio_input(&self) -> Option<&DeviceState> {
        self.audio.as_ref()?.input.as_ref()
    }

    /// Returns all known audio device summaries.
    #[must_use]
    pub fn audio_devices(&self) -> &[DeviceSummary] {
        self.audio.as_ref().map_or(&[], |a| a.devices.as_slice())
    }

    /// Returns the preferred controllable display: built-in first, then any controllable display.
    #[must_use]
    pub fn primary_display(&self) -> Option<&DisplayLevel> {
        let displays = &self.brightness.as_ref()?.displays;
        displays
            .iter()
            .find(|d| d.builtin && d.brightness.is_some())
            .or_else(|| displays.iter().find(|d| d.brightness.is_some()))
    }
}
