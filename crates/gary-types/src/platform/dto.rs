//! Pure-Rust data transfer objects crossing Gary's single [`Platform`](super::Platform) boundary.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::geometry::Rect;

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
    pub apps: Vec<AudioApp>,
    #[serde(default)]
    pub equalizer: Option<Equalizer>,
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardSnapshot {
    pub count: isize,
    pub has_text: bool,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default = "default_clipboard_access")]
    pub access: String,
    #[serde(default)]
    pub has_image: bool,
    #[serde(default)]
    pub has_files: bool,
}

impl Default for ClipboardSnapshot {
    fn default() -> Self {
        Self {
            count: 0,
            has_text: false,
            types: Vec::new(),
            access: default_clipboard_access(),
            has_image: false,
            has_files: false,
        }
    }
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
    pub artwork: Option<String>,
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

/// Process actively capturing audio input (microphone).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioMicUser {
    pub pid: i32,
    pub app: Option<String>,
    pub bundle_id: Option<String>,
}

/// Process actively producing audio output, paired with its Gary per-app volume multiplier (`0..=1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioApp {
    pub pid: i32,
    pub name: String,
    pub bundle_id: Option<String>,
    pub path: Option<String>,
    pub volume: f32,
}

/// Parametric biquad filter shape for one [`EqualizerBand`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EqualizerBandType {
    Peak,
    LowShelf,
    HighShelf,
}

/// One parametric equalizer filter band.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EqualizerBand {
    #[serde(rename = "type")]
    pub kind: EqualizerBandType,
    pub frequency: f64,
    #[serde(default)]
    pub gain: Option<f64>,
    #[serde(default)]
    pub q: Option<f64>,
}

/// Parametric system equalizer specification (`audio.setEqualizer`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Equalizer {
    #[serde(default)]
    pub preamp: Option<f64>,
    pub bands: Vec<EqualizerBand>,
}

impl Equalizer {
    pub const MAX_BANDS: usize = 16;

    /// Validates all band bounds (`bands <= 16`, finite values, `20..=20000` Hz, `-30..=30` dB, `q` in `0.1..=20.0`).
    pub fn validate(&self) -> Result<(), String> {
        if self.bands.len() > Self::MAX_BANDS {
            return Err(format!(
                "equalizer supports at most {} bands (got {})",
                Self::MAX_BANDS,
                self.bands.len()
            ));
        }
        if let Some(preamp) = self.preamp
            && (!preamp.is_finite() || !(-30.0..=30.0).contains(&preamp))
        {
            return Err(format!(
                "equalizer preamp must be between -30 and 30 dB (got {preamp})"
            ));
        }
        for (idx, band) in self.bands.iter().enumerate() {
            if !band.frequency.is_finite() || !(20.0..=20_000.0).contains(&band.frequency) {
                return Err(format!(
                    "equalizer band {idx} frequency must be between 20 and 20000 Hz"
                ));
            }
            if let Some(gain) = band.gain
                && (!gain.is_finite() || !(-30.0..=30.0).contains(&gain))
            {
                return Err(format!(
                    "equalizer band {idx} gain must be between -30 and 30 dB"
                ));
            }
            if let Some(q) = band.q
                && (!q.is_finite() || !(0.1..=20.0).contains(&q))
            {
                return Err(format!(
                    "equalizer band {idx} q must be between 0.1 and 20.0"
                ));
            }
        }
        Ok(())
    }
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

/// Target region, window, or display for screen capture/recording (`@gary/screen`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ScreenArea {
    Window {
        window: u32,
    },
    Region {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    Display {
        #[serde(default)]
        display: Option<String>,
    },
}

impl ScreenArea {
    /// Validates region geometry (`x`, `y`, `width >= 1`, `height >= 1`, all finite).
    pub fn validate(&self) -> Result<(), String> {
        if let Self::Region {
            x,
            y,
            width,
            height,
        } = *self
        {
            if !x.is_finite() || !y.is_finite() || !width.is_finite() || !height.is_finite() {
                return Err("screen region coordinates must be finite numbers".to_owned());
            }
            if width < 1.0 || height < 1.0 {
                return Err("screen region width and height must be at least 1".to_owned());
            }
        }
        Ok(())
    }
}

/// Options for `@gary/screen.capture`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenCaptureOptions {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub clipboard: bool,
}

/// Options for `@gary/screen.record`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenRecordOptions {
    #[serde(default)]
    pub audio: bool,
}

/// Rich clipboard read payload (`@gary/clipboard.read()`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardContents {
    pub count: isize,
    pub text: Option<String>,
    pub image: Option<String>,
    pub files: Vec<String>,
}

fn default_location_status() -> String {
    "notDetermined".to_owned()
}

fn default_bt_permission() -> String {
    "notDetermined".to_owned()
}

fn default_clipboard_access() -> String {
    "default".to_owned()
}

#[cfg(test)]
mod dto_validation_tests {
    use super::*;

    #[test]
    fn equalizer_validation_enforces_bounds() {
        let ok = Equalizer {
            preamp: Some(-3.0),
            bands: vec![EqualizerBand {
                kind: EqualizerBandType::Peak,
                frequency: 1000.0,
                gain: Some(4.5),
                q: Some(1.2),
            }],
        };
        assert!(ok.validate().is_ok());

        let too_many = Equalizer {
            preamp: None,
            bands: (0..17)
                .map(|_| EqualizerBand {
                    kind: EqualizerBandType::LowShelf,
                    frequency: 100.0,
                    gain: None,
                    q: None,
                })
                .collect(),
        };
        assert!(too_many.validate().is_err());

        let bad_freq = Equalizer {
            preamp: None,
            bands: vec![EqualizerBand {
                kind: EqualizerBandType::HighShelf,
                frequency: 5.0,
                gain: Some(0.0),
                q: Some(0.707),
            }],
        };
        assert!(bad_freq.validate().is_err());
    }

    #[test]
    fn screen_area_validation_and_serde_roundtrip() {
        let reg = ScreenArea::Region {
            x: 10.0,
            y: 20.0,
            width: 300.0,
            height: 200.0,
        };
        assert!(reg.validate().is_ok());
        let json = serde_json::to_string(&reg).expect("ser");
        assert_eq!(serde_json::from_str::<ScreenArea>(&json).expect("de"), reg);

        let bad = ScreenArea::Region {
            x: 0.0,
            y: 0.0,
            width: 0.5,
            height: 10.0,
        };
        assert!(bad.validate().is_err());

        let win = ScreenArea::Window { window: 42 };
        let wj = serde_json::to_string(&win).expect("ser");
        assert_eq!(serde_json::from_str::<ScreenArea>(&wj).expect("de"), win);
    }

    #[test]
    fn legacy_snapshot_json_deserializes_with_defaults() {
        let clip: ClipboardSnapshot =
            serde_json::from_str(r#"{"count":3,"hasText":true}"#).expect("clip");
        assert_eq!(clip.count, 3);
        assert!(clip.has_text);
        assert_eq!(clip.access, "default");

        let wifi: WifiSnapshot =
            serde_json::from_str(r#"{"powered":true,"ssid":"Home","rssi":-50}"#).expect("wifi");
        assert!(wifi.powered);
        assert_eq!(wifi.location, "notDetermined");

        let bt: BluetoothSnapshot =
            serde_json::from_str(r#"{"available":true,"power":true}"#).expect("bt");
        assert_eq!(bt.permission, "notDetermined");
        assert!(bt.devices.is_empty());
    }
}
