//! Single pure-Rust platform translation boundary (`Platform`) between Gary and macOS 27.3+.
//!
//! Only `crates/gary-macos` implements [`Platform`] against macOS 27.3 Apple Silicon APIs. Every
//! crate above it (`gary-core`, `gary-plugin-sdk`, `gary-shell`, `gary`) programs strictly
//! against these pure-Rust types and traits, so OS breakage touches only one mapper crate.

pub mod calendar_camera;
pub mod dto;
#[cfg(any(test, feature = "test-support"))]
pub mod fake;

pub use crate::equalizer::{
    AudioOutputKind, BiquadCoeffs, Equalizer, EqualizerBand, EqualizerBandType, EqualizerSummary,
    QuickEqPreset,
};
pub use calendar_camera::{
    CalendarEvent, CalendarSnapshot, CameraDevice, CameraFrame, CameraPosition, CameraResolution,
    CameraSystemEffects, extract_meeting_url,
};
pub use dto::{
    AirPlayTarget, AudioDeviceState, AudioDeviceSummary, AudioMicUser, AudioScope, AudioSnapshot,
    AwakeMode, BatterySnapshot, BluetoothDevice, BluetoothNearbyDevice, BluetoothSnapshot,
    BrightnessDisplay, BrightnessSnapshot, CapabilityProbe, DiagnosticsSnapshot, DockEdge,
    FocusSnapshot, InstalledApp, MediaCommand, NowPlayingSnapshot, PowerAction, RasterImage,
    RestoreState, WeatherHour, WeatherSnapshot, WifiNetwork, WifiSnapshot, WmSnapshot,
    WorkspaceInfo,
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

    /// Rasterizes a named vector symbol (SF Symbol on macOS) into premultiplied RGBA8 pixels.
    fn rasterize_symbol(&self, name: &str, point_size: f64, scale: usize) -> Option<RasterImage>;

    /// Enumerates installed application bundles visible to the launcher.
    fn installed_apps(&self) -> Vec<InstalledApp> {
        Vec::new()
    }

    /// Rasterizes the icon of an application bundle at `app_path` into straight-alpha sRGB RGBA8 pixels.
    fn rasterize_app_icon(
        &self,
        _app_path: &str,
        _point_size: f64,
        _scale: usize,
    ) -> Option<RasterImage> {
        None
    }

    /// Reveals a file or application bundle in the host file manager.
    fn reveal_in_finder(&self, _path: &str) -> Result<(), String> {
        Err("reveal_in_finder unavailable on this platform".to_owned())
    }

    /// Writes plain UTF-8 text to the host clipboard.
    fn write_clipboard_text(&self, _text: &str) -> bool {
        false
    }

    /// Reads plain UTF-8 text from the host clipboard, if available.
    fn read_clipboard_text(&self) -> Option<String> {
        None
    }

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

    /// Activates a running application by bundle identifier or name.
    fn activate_app(&self, _app: &str) -> Result<(), String> {
        Err("apps.activate unavailable on this platform".to_owned())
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

    /// Installs or clears the system-wide parametric equalizer.
    fn set_equalizer(&self, _eq: Option<Equalizer>) -> Result<(), String> {
        Err("audio equalizer unavailable on this platform".to_owned())
    }

    /// Returns the currently active system-wide equalizer configuration, if any.
    fn current_equalizer(&self) -> Option<Equalizer> {
        None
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

    /// Samples the average RGB color of the top menu-bar band of `display`'s wallpaper.
    fn sample_wallpaper_band(&self, _display: &DisplayId) -> Option<Rgba> {
        None
    }

    /// Sets the desktop wallpaper image on all active screens to `path`.
    fn set_wallpaper(&self, _path: &str) -> Result<(), String> {
        Err("set_wallpaper unavailable on this platform".to_owned())
    }

    /// Reconciles per-screen virtual desktop wallpaper windows after display changes.
    fn sync_wallpaper_displays(&self) {}

    /// Releases unused allocator magazine pages back to the OS after heavy transient work.
    fn trim_memory(&self) {}

    /// Bitmask of [`CapabilityName::bit`] feeds driven by native push listeners (`0 Hz` polling).
    fn push_capabilities(&self) -> u32 {
        0
    }

    /// Installs or clears a push-wake callback invoked whenever a native feed changes.
    fn set_feed_wake(
        &self,
        _wake: Option<std::sync::Arc<dyn Fn(crate::CapabilityName) + Send + Sync>>,
    ) {
    }

    /// Informs the platform layer whether a plugin panel for `cap` is currently mounted.
    fn set_panel_open(&self, _cap: crate::CapabilityName, _open: bool) {}

    /// Spawns a native directory watcher invoking `on_change` when entries inside `dir` change.
    ///
    /// Dropping the returned handle stops watching immediately. Returns `None` when native
    /// directory watching is unavailable on this platform.
    fn watch_directory(
        &self,
        _dir: &std::path::Path,
        _on_change: std::sync::Arc<dyn Fn() + Send + Sync>,
    ) -> Option<Box<dyn Send>> {
        None
    }

    /// Returns a cached downscaled thumbnail path for `src` (`jpeg_quality: Some(q)` for opaque
    /// JPEG backdrops, `None` for PNG preview cards), or `None` when native caching is
    /// unavailable (for example in hermetic test doubles).
    fn cached_thumbnail_path(
        &self,
        _src: &std::path::Path,
        _max_side_px: u32,
        _jpeg_quality: Option<f32>,
    ) -> Option<std::path::PathBuf> {
        None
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

    /// Releases long-lived OS resources (Bluetooth discovery) held by `holder`.
    fn stop_plugin_resources(&self, _holder: &str) {}

    /// Opens an allowed URL (meeting links, `calshow:`, `http://`, `https://`) with the host OS.
    fn open_url(&self, _url: &str) -> Result<(), String> {
        Err("open_url unavailable on this platform".to_owned())
    }

    /// Writes plain UTF-8 text to the clipboard and synthesizes paste into the previously active app.
    /// Returns `true` when paste was synthesized (otherwise text may still be on the clipboard).
    fn paste_text(&self, _text: &str) -> bool {
        false
    }

    /// Encodes straight-alpha RGBA8 pixels as PNG and writes them to the host clipboard.
    fn write_clipboard_image_png(&self, _rgba: &[u8], _width: u32, _height: u32) -> bool {
        false
    }

    /// Encodes straight-alpha RGBA8 pixels as PNG and saves them atomically to `path`.
    fn save_image_png(
        &self,
        _path: &std::path::Path,
        _rgba: &[u8],
        _width: u32,
        _height: u32,
    ) -> Result<(), String> {
        Err("save_image_png unavailable on this platform".to_owned())
    }

    /// Reads upcoming calendar events and current calendar access state.
    fn calendar_snapshot(&self) -> CalendarSnapshot {
        CalendarSnapshot::default()
    }

    /// Lists available camera capture devices.
    fn camera_devices(&self) -> Vec<CameraDevice> {
        Vec::new()
    }

    /// Reads system-wide AVFoundation video effects state for `device_id`.
    fn camera_system_effects(&self, _device_id: Option<&str>) -> CameraSystemEffects {
        CameraSystemEffects::default()
    }

    /// Enables or disables Center Stage when supported by the host and active camera.
    fn set_camera_center_stage(&self, _enabled: bool) -> bool {
        false
    }

    /// Opens the native macOS Control Center Video Effects popover.
    fn show_camera_video_effects(&self) -> bool {
        false
    }

    /// Starts live camera frame capture, delivering frames to `on_frame`.
    /// Dropping the returned guard stops capture immediately.
    fn start_camera_capture(
        &self,
        _device_id: Option<&str>,
        _resolution: CameraResolution,
        _on_frame: Arc<dyn Fn(CameraFrame) + Send + Sync>,
        _on_error: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Box<dyn Send>, String> {
        Err("camera capture unavailable on this platform".to_owned())
    }
}
