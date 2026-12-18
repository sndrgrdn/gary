//! Single pure-Rust platform translation boundary (`Platform`) between Gary and macOS 27.3+.
//!
//! Only `crates/gary-macos` implements [`Platform`] against macOS 27.3 Apple Silicon APIs. Every
//! crate above it (`gary-core`, `gary-script`, `gary-caps`, `gary-shell`, `gary`) programs strictly
//! against these pure-Rust types and traits, so OS breakage touches only one mapper crate.

pub mod dto;
#[cfg(any(test, feature = "test-support"))]
pub mod fake;

pub use dto::{
    AppInfo, AppsSnapshot, AudioDeviceState, AudioDeviceSummary, AudioScope, AudioSnapshot,
    AwakeMode, BarcodeResult, BatterySnapshot, BluetoothSnapshot, BrightnessDisplay,
    BrightnessSnapshot, CalendarEvent, CalendarInfo, CalendarSnapshot, CapabilityProbe,
    ClipboardSnapshot, DiagnosticsSnapshot, DockEdge, DockSnapshot, FocusSnapshot, InstalledApp,
    MediaCommand, NotificationPost, NowPlayingSnapshot, PasteResult, PlatformEvent, PowerAction,
    RasterImage, RestoreState, SessionSnapshot, SystemSnapshot, TrayItem, TrayPressButton,
    TrayPressOptions, TraySnapshot, WallpaperInfo, WifiSnapshot,
};

use crate::color::Rgba;
use crate::geometry::{DisplayInfo, SurfaceLayer};
use crate::id::{DisplayId, Pid};
use crate::input::HyperKeySpec;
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

    /// Executes a power lifecycle action (sleep, lock, restart, shut down, log out).
    fn power_action(&self, _action: PowerAction) -> Result<(), String> {
        Err("power action unavailable on this platform".to_owned())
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
}
