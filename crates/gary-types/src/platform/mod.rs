//! Single pure-Rust platform translation boundary (`Platform`) between Gary and macOS 27.3+.
//!
//! Only `crates/gary-macos` implements [`Platform`] against macOS 27.3 Apple Silicon APIs. Every
//! crate above it (`gary-core`, `gary-script`, `gary-caps`, `gary-shell`, `gary`) programs strictly
//! against these pure-Rust types and traits, so OS breakage touches only one mapper crate.

pub mod dto;
#[cfg(any(test, feature = "test-support"))]
pub mod fake;

pub use dto::{
    AirPlayTarget, AppInfo, AppsSnapshot, AudioApp, AudioDeviceState, AudioDeviceSummary,
    AudioMicUser, AudioScope, AudioSnapshot, AwakeMode, BarcodeResult, BatterySnapshot,
    BluetoothDevice, BluetoothNearbyDevice, BluetoothSnapshot, BrightnessDisplay,
    BrightnessSnapshot, CalendarEvent, CalendarInfo, CalendarSnapshot, CapabilityProbe,
    ClipboardContents, ClipboardSnapshot, DiagnosticsSnapshot, DockEdge, DockSnapshot, Equalizer,
    EqualizerBand, EqualizerBandType, FocusSnapshot, InstalledApp, MediaCommand, NotificationPost,
    NowPlayingSnapshot, PasteResult, PowerAction, RasterImage, RestoreState, ScreenArea,
    ScreenCaptureOptions, ScreenRecordOptions, SessionSnapshot, SystemSnapshot, TrayItem,
    TrayPressButton, TrayPressOptions, TraySnapshot, WallpaperInfo, WifiNetwork, WifiSnapshot,
};

use crate::color::Rgba;
use crate::geometry::{DisplayInfo, SurfaceLayer};
use crate::id::{DisplayId, Pid};
use std::collections::BTreeSet;
use std::sync::Arc;

use crate::input::{Hotkey, HyperKeySpec, MediaKey, MediaKeyEvent};
use crate::permissions::PermissionsPort;

/// Single translation trait ("the mapper") between macOS 27.3 and Gary's pure-Rust stack.
pub trait Platform: Send + Sync + 'static {
    /// Returns Gary's dedicated flat permissions layer.
    fn permissions(&self) -> &dyn PermissionsPort;

    /// Maps a logical [`SurfaceLayer`] to the host windowing Z-level integer.
    fn window_level(&self, layer: SurfaceLayer) -> isize;

    /// Enumerates all currently active displays with primary display at index `0`.
    fn snapshot_displays(&self) -> Vec<DisplayInfo>;

    /// Reads the current plain-text string from the system clipboard.
    fn read_clipboard_text(&self) -> Option<String>;

    /// Replaces the system clipboard plain-text contents.
    fn write_clipboard_text(&self, text: &str) -> bool;

    /// Reads lightweight clipboard change-counter metadata.
    fn clipboard_snapshot(&self) -> ClipboardSnapshot {
        ClipboardSnapshot {
            count: 0,
            has_text: self.read_clipboard_text().is_some(),
            ..ClipboardSnapshot::default()
        }
    }

    /// Reads display brightness (`0.0..=1.0`) for `display` (or primary display if `None`).
    fn get_brightness(&self, display: Option<&DisplayId>) -> Option<f32>;

    /// Sets display brightness (`0.0..=1.0`) for `display` (or primary display if `None`).
    fn set_brightness(&self, display: Option<&DisplayId>, level: f32) -> bool;

    /// Reads brightness across all active displays.
    fn brightness_snapshot(&self) -> BrightnessSnapshot {
        let displays = self
            .snapshot_displays()
            .into_iter()
            .map(|d| {
                let b = self.get_brightness(Some(&d.id));
                BrightnessDisplay {
                    id: d.id.to_string(),
                    builtin: d.index == 0,
                    brightness: b,
                    control: b.map(|_| "displayservices".to_owned()),
                }
            })
            .collect();
        BrightnessSnapshot { displays }
    }

    /// Hides or restores the native menu bar.
    fn set_menubar_hidden(&self, hidden: bool) -> bool;

    /// Reads whether the native Dock auto-hides.
    fn get_dock_autohide(&self) -> Option<bool>;

    /// Sets native Dock auto-hide state.
    fn set_dock_autohide(&self, enabled: bool) -> bool;

    /// Reserves or releases space on a Dock edge.
    fn set_dock_reserve(&self, reserve: Option<(DockEdge, f64)>) -> bool;

    /// Reads current Dock state (autohide + geometry).
    fn dock_snapshot(&self) -> DockSnapshot {
        DockSnapshot {
            autohide: self.get_dock_autohide().unwrap_or(false),
            rect: None,
        }
    }

    /// Rasterizes a named vector symbol (SF Symbol on macOS) into premultiplied RGBA8 pixels.
    fn rasterize_symbol(&self, name: &str, point_size: f64, scale: usize) -> Option<RasterImage>;

    /// Rasterizes the OS icon for the application bundle at `app_path` into premultiplied RGBA8 pixels.
    fn rasterize_app_icon(
        &self,
        _app_path: &std::path::Path,
        _point_size: f64,
        _scale: usize,
    ) -> Option<RasterImage> {
        None
    }

    /// Samples read-only CPU load averages and logical core count.
    fn system_snapshot(&self) -> SystemSnapshot;

    /// Local timezone offset from UTC in seconds (0 in pure deterministic tests).
    fn local_utc_offset_secs(&self) -> i32 {
        0
    }

    /// Runs read-only diagnostics without mutating host state.
    fn diagnostics(&self) -> DiagnosticsSnapshot;

    /// Samples battery state (`battery` topic).
    fn battery_snapshot(&self) -> BatterySnapshot {
        BatterySnapshot::default()
    }

    /// Lists running and frontmost desktop applications (`apps` topic).
    fn apps_snapshot(&self) -> AppsSnapshot {
        AppsSnapshot::default()
    }

    /// Lists installed application bundles.
    fn installed_apps(&self) -> Vec<InstalledApp> {
        Vec::new()
    }

    /// Launches an application by bundle identifier, name, or `.app` path.
    fn launch_app(&self, _app: &str) -> Result<AppInfo, String> {
        Err("apps.launch unavailable on this platform".to_owned())
    }

    /// Activates a running application by bundle identifier or name.
    fn activate_app(&self, _app: &str) -> Result<AppInfo, String> {
        Err("apps.activate unavailable on this platform".to_owned())
    }

    /// Requests termination of matching running applications, returning count asked.
    fn quit_app(&self, _app: &str) -> usize {
        0
    }

    /// Restores keyboard focus to a previously active process.
    fn restore_app_focus(&self, _pid: Pid) -> bool {
        false
    }

    /// Samples audio endpoints and default volume/mute (`audio` topic).
    fn audio_snapshot(&self) -> AudioSnapshot {
        AudioSnapshot::default()
    }

    /// Sets default output or input volume (`0.0..=1.0`).
    fn set_audio_volume(&self, _scope: AudioScope, _volume: f32) -> bool {
        false
    }

    /// Sets default output or input mute state.
    fn set_audio_muted(&self, _scope: AudioScope, _muted: bool) -> bool {
        false
    }

    /// Sets the default output or input audio device by ID.
    fn set_default_audio_device(&self, _scope: AudioScope, _device_id: &str) -> bool {
        false
    }

    /// Samples Bluetooth controller state (`bluetooth` topic).
    fn bluetooth_snapshot(&self) -> BluetoothSnapshot {
        BluetoothSnapshot::default()
    }

    /// Sets Bluetooth controller power state.
    fn set_bluetooth_power(&self, _enabled: bool) -> bool {
        false
    }

    /// Samples active Focus / Do Not Disturb mode (`focus` topic).
    fn focus_snapshot(&self) -> FocusSnapshot {
        FocusSnapshot::default()
    }

    /// Samples desktop lock/session state (`session` topic).
    fn session_snapshot(&self) -> SessionSnapshot {
        SessionSnapshot::default()
    }

    /// Samples active Wi-Fi status (`wifi` topic).
    fn wifi_snapshot(&self) -> WifiSnapshot {
        WifiSnapshot::default()
    }

    /// Samples now-playing media metadata (`nowplaying` topic).
    fn now_playing_snapshot(&self) -> NowPlayingSnapshot {
        NowPlayingSnapshot::default()
    }

    /// Sends a media playback control command.
    fn send_media_command(&self, _cmd: MediaCommand) -> bool {
        false
    }

    /// Seeks the active now-playing track to `seconds`.
    fn seek_media(&self, _seconds: f64) -> bool {
        false
    }

    /// Samples calendar availability and revision count (`calendar` topic).
    fn calendar_snapshot(&self) -> CalendarSnapshot {
        CalendarSnapshot::default()
    }

    /// Lists user calendars from EventKit.
    fn calendar_list(&self) -> Result<Vec<CalendarInfo>, String> {
        Ok(Vec::new())
    }

    /// Lists calendar events overlapping `[start_ms, end_ms]` (Unix epoch milliseconds).
    fn calendar_events(&self, _start_ms: i64, _end_ms: i64) -> Result<Vec<CalendarEvent>, String> {
        Ok(Vec::new())
    }

    /// Invokes the native macOS screen color sampler, returning `#rrggbb` or `None` on Escape.
    fn pick_color(&self) -> Result<Option<String>, String> {
        Err("colorpicker unavailable on this platform".to_owned())
    }

    /// Samples menu-bar tray status items (`tray` topic).
    fn tray_snapshot(&self) -> TraySnapshot {
        TraySnapshot::default()
    }

    /// Presses a menu-bar tray item by `id`, returning whether it opened a menu/popover.
    fn tray_press(&self, _id: &str, _opts: &TrayPressOptions) -> Result<bool, String> {
        Err("tray.press unavailable on this platform".to_owned())
    }

    /// Activates, updates, or releases the native Hyper key event tap and Caps Lock remapping.
    fn set_hyperkey(&self, _spec: Option<HyperKeySpec>) -> Result<(), String> {
        Ok(())
    }

    /// Intercepts and swallows global hotkeys at the OS level, invoking `on_press` on each match.
    /// Passing an empty set tears down the tap.
    fn set_global_hotkeys(
        &self,
        _hotkeys: BTreeSet<Hotkey>,
        _on_press: Option<Arc<dyn Fn(Hotkey) + Send + Sync>>,
    ) -> Result<(), String> {
        Ok(())
    }

    /// Intercepts and swallows the claimed hardware media keys at the OS level, invoking `on_event`
    /// on each press/release. Passing an empty set tears down the tap.
    fn set_media_key_claims(
        &self,
        _keys: BTreeSet<MediaKey>,
        _on_event: Option<Arc<dyn Fn(MediaKeyEvent) + Send + Sync>>,
    ) -> Result<(), String> {
        Ok(())
    }

    /// Executes a power lifecycle action (sleep, lock, restart, shut down, log out).
    fn power_action(&self, _action: PowerAction) -> Result<(), String> {
        Err("power action unavailable on this platform".to_owned())
    }

    /// Returns the currently active sleep-prevention assertion mode.
    fn stay_awake_mode(&self) -> AwakeMode {
        AwakeMode::Off
    }

    /// Holds or releases a sleep-prevention assertion.
    fn set_stay_awake(&self, _mode: AwakeMode) -> Result<(), String> {
        Ok(())
    }

    /// Pastes the clipboard into the frontmost non-Gary application.
    fn paste_into_frontmost(&self) -> Result<PasteResult, String> {
        Err("paste unavailable on this platform".to_owned())
    }

    /// Posts a native OS notification.
    fn post_notification(&self, _post: &NotificationPost) -> Result<(), String> {
        Err("notifications unavailable on this platform".to_owned())
    }

    /// Reads current wallpaper paths across all displays.
    fn get_wallpapers(&self) -> Vec<WallpaperInfo> {
        Vec::new()
    }

    /// Sets the desktop wallpaper on `display` (or all displays if `None`).
    fn set_wallpaper(&self, _path: &str, _display: Option<&DisplayId>) -> Result<(), String> {
        Err("wallpaper.set unavailable on this platform".to_owned())
    }

    /// Samples the average RGB color of the top menu-bar band of `display`'s wallpaper.
    fn sample_wallpaper_band(&self, _display: &DisplayId) -> Option<Rgba> {
        None
    }

    /// Runs Vision OCR text recognition on a readable image file path.
    fn vision_read_text(&self, _image_path: &str) -> Result<String, String> {
        Err("vision unavailable on this platform".to_owned())
    }

    /// Runs Vision barcode / QR code detection on a readable image file path.
    fn vision_read_codes(&self, _image_path: &str) -> Result<Vec<BarcodeResult>, String> {
        Err("vision unavailable on this platform".to_owned())
    }

    /// Sets a per-application output volume multiplier (`0.0..=1.0`) via process audio tap.
    fn set_app_volume(&self, _pid: i32, _volume: f32) -> Result<(), String> {
        Err("per-app volume unavailable on this platform".to_owned())
    }

    /// Applies or disables (`None`) the system parametric equalizer.
    fn set_equalizer(&self, _eq: Option<Equalizer>) -> Result<(), String> {
        Err("system equalizer unavailable on this platform".to_owned())
    }

    /// Lists available AirPlay audio targets and which one is currently selected.
    fn airplay_targets(&self) -> Result<Vec<AirPlayTarget>, String> {
        Err("airplay unavailable on this platform".to_owned())
    }

    /// Selects an AirPlay audio target by display name.
    fn select_airplay(&self, _name: &str) -> Result<(), String> {
        Err("airplay unavailable on this platform".to_owned())
    }

    /// Enables or disables the primary Wi-Fi interface power.
    fn wifi_set_power(&self, _enabled: bool) -> Result<(), String> {
        Err("wifi power control unavailable on this platform".to_owned())
    }

    /// Scans nearby Wi-Fi networks sorted by descending signal strength.
    fn wifi_scan(&self) -> Result<Vec<WifiNetwork>, String> {
        Err("wifi scan unavailable on this platform".to_owned())
    }

    /// Joins a Wi-Fi network by SSID and optional password.
    fn wifi_join(&self, _ssid: &str, _password: Option<&str>) -> Result<String, String> {
        Err("wifi join unavailable on this platform".to_owned())
    }

    /// Removes a preferred Wi-Fi network by SSID.
    fn wifi_forget(&self, _ssid: &str) -> Result<String, String> {
        Err("wifi forget unavailable on this platform".to_owned())
    }

    /// Prompts for Location permission required to read Wi-Fi SSIDs/BSSIDs.
    fn wifi_request_location(&self) -> Result<String, String> {
        Err("location request unavailable on this platform".to_owned())
    }

    /// Connects to a paired Bluetooth device by address.
    fn bluetooth_connect(&self, _address: &str) -> Result<String, String> {
        Err("bluetooth connect unavailable on this platform".to_owned())
    }

    /// Disconnects a connected Bluetooth device by address.
    fn bluetooth_disconnect(&self, _address: &str) -> Result<String, String> {
        Err("bluetooth disconnect unavailable on this platform".to_owned())
    }

    /// Pairs with a nearby Bluetooth device by address.
    fn bluetooth_pair(&self, _address: &str) -> Result<String, String> {
        Err("bluetooth pair unavailable on this platform".to_owned())
    }

    /// Starts or stops ref-counted nearby Bluetooth device discovery for `holder`.
    fn bluetooth_discover(&self, _holder: &str, _on: bool) -> Result<(), String> {
        Err("bluetooth discovery unavailable on this platform".to_owned())
    }

    /// Triggers Bluetooth permission request and returns current permission state string.
    fn bluetooth_request_access(&self) -> Result<String, String> {
        Err("bluetooth access request unavailable on this platform".to_owned())
    }

    /// Launches an interactive display/window/region selection overlay.
    fn screen_select(&self) -> Result<Option<ScreenArea>, String> {
        Err("interactive screen selection unavailable on this platform".to_owned())
    }

    /// Captures a screenshot of `area` to PNG file (and optionally clipboard), returning its path.
    fn screen_capture(
        &self,
        _area: ScreenArea,
        _opts: ScreenCaptureOptions,
    ) -> Result<String, String> {
        Err("screen capture unavailable on this platform".to_owned())
    }

    /// Starts a screen recording of `area` to `path` owned by `holder`.
    fn screen_record(
        &self,
        _holder: &str,
        _area: ScreenArea,
        _path: String,
        _opts: ScreenRecordOptions,
    ) -> Result<String, String> {
        Err("screen recording unavailable on this platform".to_owned())
    }

    /// Stops the active screen recording owned by `holder`, returning its saved file path.
    fn screen_stop_recording(&self, _holder: &str) -> Result<Option<String>, String> {
        Err("screen recording unavailable on this platform".to_owned())
    }

    /// Releases long-lived OS resources (Bluetooth discovery, active recordings) held by `holder`.
    fn stop_plugin_resources(&self, _holder: &str) {}

    /// Reads rich clipboard contents (text, saved PNG image path, and file paths).
    fn read_clipboard(&self) -> ClipboardContents {
        ClipboardContents {
            count: self.clipboard_snapshot().count,
            text: self.read_clipboard_text(),
            image: None,
            files: Vec::new(),
        }
    }

    /// Writes plain text to the clipboard, optionally marking it concealed.
    fn write_clipboard_text_concealed(&self, text: &str, _concealed: bool) -> bool {
        self.write_clipboard_text(text)
    }

    /// Writes an image file to the clipboard as PNG + TIFF, returning the new change count.
    fn write_clipboard_image(&self, _path: &std::path::Path) -> Result<isize, String> {
        Err("clipboard image write unavailable on this platform".to_owned())
    }

    /// Writes file URLs to the clipboard, returning the new change count.
    fn write_clipboard_files(&self, _paths: &[std::path::PathBuf]) -> Result<isize, String> {
        Err("clipboard file write unavailable on this platform".to_owned())
    }
}
