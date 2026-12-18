//! Pure-Rust data transfer objects crossing Gary's single [`Platform`](super::Platform) boundary.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::color::Rgba;
use crate::geometry::Rect;
use crate::id::{DisplayId, Pid};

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

/// Premultiplied RGBA8 bitmap returned by symbol/icon rasterization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RasterImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Read-only system health snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemSnapshot {
    pub load_1m: f64,
    pub load_5m: f64,
    pub load_15m: f64,
    pub cpu_count: usize,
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
    pub vision_available: bool,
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

/// One running desktop application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub app: Option<String>,
    pub name: String,
    pub pid: i32,
    pub path: Option<String>,
    pub active: bool,
    pub hidden: bool,
}

/// One installed desktop application bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApp {
    pub name: String,
    pub path: String,
    pub app: Option<String>,
}

/// Snapshot of frontmost and running applications (`apps` topic).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppsSnapshot {
    pub frontmost: Option<AppInfo>,
    pub running: Vec<AppInfo>,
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
    pub output: bool,
    pub input: bool,
}

/// Active state of the default output or input audio device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceState {
    pub id: String,
    pub name: String,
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
}

/// Brightness reading for one display (`brightness` topic).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrightnessDisplay {
    pub id: String,
    pub builtin: bool,
    pub brightness: Option<f32>,
    pub control: Option<String>,
}

/// Snapshot of all display brightness levels (`brightness` topic).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrightnessSnapshot {
    pub displays: Vec<BrightnessDisplay>,
}

/// Snapshot of pasteboard metadata (`clipboard` topic).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardSnapshot {
    pub count: isize,
    pub has_text: bool,
}

/// Snapshot of Dock auto-hide and geometry (`dock` topic/state).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockSnapshot {
    pub autohide: bool,
    pub rect: Option<Rect>,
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

/// Snapshot of desktop session lock state (`session` topic).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshot {
    pub locked: bool,
    pub active: bool,
}

impl Default for SessionSnapshot {
    fn default() -> Self {
        Self {
            locked: false,
            active: true,
        }
    }
}

/// Snapshot of active Wi-Fi interface (`wifi` topic).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WifiSnapshot {
    pub powered: bool,
    pub ssid: Option<String>,
    pub rssi: Option<i32>,
}

/// Snapshot of Bluetooth controller power and paired devices (`bluetooth` topic).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BluetoothSnapshot {
    pub available: bool,
    pub power: Option<bool>,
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
}

/// Wallpaper entry for one display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperInfo {
    pub display: String,
    pub path: Option<String>,
}

/// Detected barcode / QR code returned by Vision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BarcodeResult {
    pub symbology: String,
    pub payload: Option<String>,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AwakeMode {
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

/// Payload for posting a native OS notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationPost {
    pub title: String,
    pub subtitle: Option<String>,
    pub body: Option<String>,
    pub sound: bool,
}

/// Result of pasting into the frontmost application.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasteResult {
    pub app: Option<String>,
    pub name: Option<String>,
}

/// Asynchronous OS event pushed from platform watchers into the shell event loop.
#[derive(Debug, Clone, PartialEq)]
pub enum PlatformEvent {
    ConfigChanged,
    DisplaysChanged,
    WallpaperChanged,
    TopEdgeEntered {
        display: DisplayId,
        native_menu_bar_shown: bool,
    },
    MenuBarRevealSampled {
        display: DisplayId,
        pointer_in_band: bool,
        native_menu_bar_revealed: bool,
    },
    WallpaperBandSampled {
        display: DisplayId,
        average: Rgba,
    },
    FocusRestored(Pid),
}

/// Summary of one macOS Calendar source (`calendar.calendars()`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarInfo {
    pub id: String,
    pub title: String,
    pub color: String,
    pub source: String,
}

/// One calendar event in a date range (`calendar.events(startMs, endMs)`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEvent {
    pub id: String,
    pub calendar: String,
    pub title: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub all_day: bool,
    pub location: Option<String>,
    pub color: String,
}

/// Snapshot of calendar availability & change revision (`calendar` topic).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarSnapshot {
    pub available: bool,
    pub reason: Option<String>,
    pub count: u64,
}

/// One status item visible in the macOS menu-bar tray (`tray` topic).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayItem {
    pub id: String,
    pub app: String,
    pub name: String,
    pub pid: i32,
    pub title: Option<String>,
    pub description: Option<String>,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub icon: Option<String>,
}

/// Snapshot of menu-bar tray status items (`tray` topic).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraySnapshot {
    pub available: bool,
    pub reason: Option<String>,
    pub items: Vec<TrayItem>,
}

/// Mouse button used when pressing a menu-bar tray item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrayPressButton {
    #[default]
    Left,
    Right,
}

/// Options for pressing a menu-bar tray item (`tray.press(id, opts)`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayPressOptions {
    pub button: TrayPressButton,
    pub modifiers: Vec<String>,
}
