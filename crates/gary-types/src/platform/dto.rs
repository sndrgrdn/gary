//! Pure-Rust data transfer objects crossing Gary's single [`Platform`](super::Platform) boundary.

use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::equalizer::{Equalizer, EqualizerSummary};

/// Validated screen edge for Dock space reservation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockEdge {
    Bottom,
    Left,
    Right,
}

impl DockEdge {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bottom" => Some(Self::Bottom),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            _ => None,
        }
    }
}

impl fmt::Display for DockEdge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Installed macOS application bundle discovered by [`Platform::installed_apps`](super::Platform::installed_apps).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledApp {
    pub name: String,
    pub path: String,
    pub bundle_id: Option<String>,
}

/// Straight-alpha sRGB RGBA8 bitmap returned by symbol/icon rasterization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RasterImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Persisted crash-recovery snapshot of OS desktop state claimed by Gary.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestoreState {
    pub pid: i32,
    pub menubar_hidden: bool,
    pub dock_autohide_prior: Option<bool>,
}

/// Pure feature-level probe result (no Apple framework paths or private symbol names leak out).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityProbe {
    pub feature: String,
    pub available: bool,
}

/// Platform health snapshot reported by `gary doctor`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsSnapshot {
    pub features: Vec<CapabilityProbe>,
    pub symbols_available: bool,
    pub display_count: usize,
}

/// Battery telemetry snapshot (`battery` topic).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatterySnapshot {
    pub present: bool,
    pub percent: Option<f64>,
    pub charging: bool,
    pub source: String,
}

impl Default for BatterySnapshot {
    fn default() -> Self {
        Self {
            present: false,
            percent: None,
            charging: false,
            source: "ac".to_owned(),
        }
    }
}

/// Audio direction scope for volume/mute/device operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioScope {
    Output,
    Input,
}

impl AudioScope {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "output" => Some(Self::Output),
            "input" => Some(Self::Input),
            _ => None,
        }
    }
}

/// Summary of one audio endpoint device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceSummary {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub transport: String,
    pub output: bool,
    pub input: bool,
}

/// Active state of the default output or input audio device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceState {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub transport: String,
    pub volume: Option<f32>,
    pub muted: Option<bool>,
}

/// Snapshot of system audio devices and active endpoints (`audio` topic).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSnapshot {
    pub devices: Vec<AudioDeviceSummary>,
    pub output: Option<AudioDeviceState>,
    pub input: Option<AudioDeviceState>,
    #[serde(default)]
    pub microphone: Vec<AudioMicUser>,
    #[serde(default)]
    pub equalizer: Option<Equalizer>,
    #[serde(default)]
    pub eq_summary: Option<EqualizerSummary>,
}

/// Brightness reading for one display (`brightness` topic).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrightnessDisplay {
    pub id: String,
    pub builtin: bool,
    pub brightness: Option<f32>,
}

/// Snapshot of all display brightness levels (`brightness` topic).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrightnessSnapshot {
    pub displays: Vec<BrightnessDisplay>,
}

/// Snapshot of macOS Focus / Do Not Disturb mode (`focus` topic).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusSnapshot {
    pub available: bool,
    pub active: bool,
    pub mode: Option<String>,
    pub name: Option<String>,
}

/// Snapshot of active Wi-Fi interface (`wifi` topic).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WifiSnapshot {
    pub powered: bool,
    #[serde(default)]
    pub power: Option<bool>,
    #[serde(default)]
    pub available: bool,
    #[serde(default = "default_location_status")]
    pub location: String,
    #[serde(default)]
    pub interface: Option<String>,
    #[serde(default)]
    pub connected: bool,
    pub ssid: Option<String>,
    #[serde(default)]
    pub bssid: Option<String>,
    pub rssi: Option<i32>,
    #[serde(default)]
    pub noise: Option<i32>,
    #[serde(default)]
    pub channel: Option<i32>,
    #[serde(default)]
    pub transmit_rate: Option<f64>,
    #[serde(default)]
    pub networks: Option<Vec<WifiNetwork>>,
}

impl Default for WifiSnapshot {
    fn default() -> Self {
        Self {
            powered: false,
            power: None,
            available: false,
            location: default_location_status(),
            interface: None,
            connected: false,
            ssid: None,
            bssid: None,
            rssi: None,
            noise: None,
            channel: None,
            transmit_rate: None,
            networks: None,
        }
    }
}

/// Snapshot of Bluetooth controller power and paired devices (`bluetooth` topic).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BluetoothSnapshot {
    pub available: bool,
    #[serde(default = "default_bt_permission")]
    pub permission: String,
    pub power: Option<bool>,
    #[serde(default)]
    pub devices: Vec<BluetoothDevice>,
    #[serde(default)]
    pub nearby: Vec<BluetoothNearbyDevice>,
    #[serde(default)]
    pub missing: Vec<String>,
}

impl Default for BluetoothSnapshot {
    fn default() -> Self {
        Self {
            available: false,
            permission: default_bt_permission(),
            power: None,
            devices: Vec::new(),
            nearby: Vec::new(),
            missing: Vec::new(),
        }
    }
}

/// Snapshot of a single workspace reported by `gary-wm`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceInfo {
    pub id: String,
    pub focused: bool,
    pub visible: bool,
    pub occupied: bool,
    pub monitor: String,
}

/// Snapshot of live workspace state reported by `gary-wm` (`wm` topic).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WmSnapshot {
    pub running: bool,
    pub workspaces: Vec<WorkspaceInfo>,
}

/// One hourly temperature forecast entry inside [`WeatherSnapshot`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherHour {
    pub hour: u8,
    pub temperature_c: f32,
}

/// Weather snapshot published on the `weather` topic.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherSnapshot {
    pub temperature_c: f32,
    pub weather_code: u16,
    pub condition: String,
    pub place: String,
    #[serde(default)]
    pub hourly: Vec<WeatherHour>,
}

/// Snapshot of currently playing media (`nowplaying` topic).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NowPlayingSnapshot {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub is_playing: bool,
    pub duration: Option<f64>,
    #[serde(default)]
    pub elapsed: Option<f64>,
    #[serde(default)]
    pub artwork: Option<Arc<str>>,
}

/// System power lifecycle action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PowerAction {
    Sleep,
    Lock,
    Restart,
    ShutDown,
    LogOut,
}

/// Power assertion sleep-prevention mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AwakeMode {
    #[default]
    Off,
    System,
    Display,
}

impl AwakeMode {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" => Some(Self::Off),
            "system" => Some(Self::System),
            "display" => Some(Self::Display),
            _ => None,
        }
    }
}

/// Media playback control command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
}

impl MediaCommand {
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "play" => Some(Self::Play),
            "pause" => Some(Self::Pause),
            "toggle" | "playpause" => Some(Self::Toggle),
            "next" => Some(Self::Next),
            "previous" | "prev" => Some(Self::Previous),
            _ => None,
        }
    }
}

/// Process actively capturing audio input (microphone).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioMicUser {
    pub pid: i32,
    pub app: Option<String>,
}

/// One AirPlay output route returned by `audio.airplay()`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AirPlayTarget {
    pub name: String,
    pub selected: bool,
}

/// One scanned Wi-Fi network returned by `wifi.scan()`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WifiNetwork {
    pub ssid: Option<String>,
    pub bssid: Option<String>,
    pub rssi: i32,
    pub noise: i32,
    pub channel: Option<i32>,
    pub secure: bool,
    pub known: bool,
}

/// One paired Bluetooth device in [`BluetoothSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BluetoothDevice {
    pub address: String,
    pub name: Option<String>,
    pub connected: bool,
    pub battery: Option<u8>,
}

/// One discovered nearby unpaired Bluetooth device in [`BluetoothSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BluetoothNearbyDevice {
    pub address: String,
    pub name: Option<String>,
}

fn default_location_status() -> String {
    "notDetermined".to_owned()
}

fn default_bt_permission() -> String {
    "notDetermined".to_owned()
}
