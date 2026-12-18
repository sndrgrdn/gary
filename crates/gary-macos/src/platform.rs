//! Single macOS 27.3 Apple Silicon implementation of [`gary_types::Platform`].

use gary_types::{
    AppInfo, AppsSnapshot, AudioScope, AudioSnapshot, AwakeMode, BarcodeResult, BatterySnapshot,
    BluetoothSnapshot, ClipboardSnapshot, DiagnosticsSnapshot, DisplayId, DisplayInfo, DockEdge,
    DockSnapshot, FocusSnapshot, InstalledApp, MediaCommand, MediaKey, NotificationPost,
    NowPlayingSnapshot, PasteResult, PermissionsPort, Pid, Platform, PowerAction, RasterImage,
    Rgba, SessionSnapshot, SurfaceLayer, SystemSnapshot, WallpaperInfo, WifiSnapshot,
};

use crate::permissions::MacosPermissions;
use crate::{
    apps, audio, battery, calendar, clipboard, colorpicker, display, hyperkey, nowplaying, power,
    spi, symbols, system, telemetry, tray, vision, wallpaper,
};

/// The single macOS 27.3 translation adapter ("the mapper") implementing [`Platform`].
#[derive(Debug, Default)]
pub struct MacosPlatform {
    permissions: MacosPermissions,
}

impl MacosPlatform {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            permissions: MacosPermissions::new(),
        }
    }

    /// Maps a macOS `NX_KEYTYPE_*` hardware media key code to Gary's pure [`MediaKey`].
    #[must_use]
    pub const fn media_key_from_nx_code(code: u32) -> Option<MediaKey> {
        match code {
            0 => Some(MediaKey::VolumeUp),
            1 => Some(MediaKey::VolumeDown),
            2 => Some(MediaKey::BrightnessUp),
            3 => Some(MediaKey::BrightnessDown),
            7 => Some(MediaKey::Mute),
            16 => Some(MediaKey::Play),
            17 | 19 => Some(MediaKey::Next),
            18 | 20 => Some(MediaKey::Previous),
            21 => Some(MediaKey::IlluminationUp),
            22 => Some(MediaKey::IlluminationDown),
            _ => None,
        }
    }

    fn parse_cg_display_id(display: Option<&DisplayId>) -> u32 {
        display
            .and_then(|id| id.as_str().strip_prefix("cg-"))
            .and_then(|num| num.parse::<u32>().ok())
            .unwrap_or_else(display::main_display_cg_id)
    }
}

impl Platform for MacosPlatform {
    fn permissions(&self) -> &dyn PermissionsPort {
        &self.permissions
    }

    fn window_level(&self, layer: SurfaceLayer) -> isize {
        match layer {
            SurfaceLayer::Desktop => -2_147_483_623,
            SurfaceLayer::Below => -1,
            SurfaceLayer::Normal => 0,
            SurfaceLayer::Top => 24,
            SurfaceLayer::Overlay => 25,
            SurfaceLayer::Notch => 26,
        }
    }

    fn snapshot_displays(&self) -> Vec<DisplayInfo> {
        display::snapshot_displays()
    }

    fn read_clipboard_text(&self) -> Option<String> {
        clipboard::read_text()
    }

    fn write_clipboard_text(&self, text: &str) -> bool {
        clipboard::write_text(text)
    }

    fn clipboard_snapshot(&self) -> ClipboardSnapshot {
        clipboard::clipboard_snapshot()
    }

    fn get_brightness(&self, display: Option<&DisplayId>) -> Option<f32> {
        spi::get_builtin_brightness(Self::parse_cg_display_id(display))
    }

    fn set_brightness(&self, display: Option<&DisplayId>, level: f32) -> bool {
        spi::set_builtin_brightness(Self::parse_cg_display_id(display), level)
    }

    fn set_menubar_hidden(&self, hidden: bool) -> bool {
        spi::set_menubar_hidden(hidden)
    }

    fn get_dock_autohide(&self) -> Option<bool> {
        spi::get_dock_autohide()
    }

    fn set_dock_autohide(&self, enabled: bool) -> bool {
        spi::set_dock_autohide(enabled)
    }

    fn set_dock_reserve(&self, reserve: Option<(DockEdge, f64)>) -> bool {
        spi::set_dock_reserve(reserve)
    }

    fn dock_snapshot(&self) -> DockSnapshot {
        DockSnapshot {
            autohide: spi::get_dock_autohide().unwrap_or(false),
            rect: spi::get_dock_rect().map(|(r, _, _)| r),
        }
    }

    fn rasterize_symbol(&self, name: &str, point_size: f64, scale: usize) -> Option<RasterImage> {
        symbols::rasterize_sf_symbol(name, point_size, scale)
    }

    fn system_snapshot(&self) -> SystemSnapshot {
        system::system_snapshot()
    }

    fn local_utc_offset_secs(&self) -> i32 {
        telemetry::local_utc_offset_secs()
    }

    fn diagnostics(&self) -> DiagnosticsSnapshot {
        DiagnosticsSnapshot {
            features: spi::probe_capabilities(),
            vision_available: vision::vision_requests_available(),
            symbols_available: symbols::rasterize_sf_symbol("battery.100", 14.0, 2).is_some(),
            display_count: display::snapshot_displays().len(),
        }
    }

    fn battery_snapshot(&self) -> BatterySnapshot {
        battery::battery_snapshot()
    }

    fn apps_snapshot(&self) -> AppsSnapshot {
        apps::apps_snapshot()
    }

    fn installed_apps(&self) -> Vec<InstalledApp> {
        apps::installed_apps()
    }

    fn launch_app(&self, app: &str) -> Result<AppInfo, String> {
        apps::launch_app(app)
    }

    fn activate_app(&self, app: &str) -> Result<AppInfo, String> {
        apps::activate_app(app)
    }

    fn quit_app(&self, app: &str) -> usize {
        apps::quit_app(app)
    }

    fn restore_app_focus(&self, pid: Pid) -> bool {
        apps::restore_app_focus(pid)
    }

    fn audio_snapshot(&self) -> AudioSnapshot {
        audio::audio_snapshot()
    }

    fn set_audio_volume(&self, scope: AudioScope, volume: f32) -> bool {
        audio::set_volume(scope, volume)
    }

    fn set_audio_muted(&self, scope: AudioScope, muted: bool) -> bool {
        audio::set_muted(scope, muted)
    }

    fn set_default_audio_device(&self, scope: AudioScope, device_id: &str) -> bool {
        audio::set_default_device(scope, device_id)
    }

    fn bluetooth_snapshot(&self) -> BluetoothSnapshot {
        let power = spi::get_bluetooth_power();
        BluetoothSnapshot {
            available: power.is_some(),
            power,
        }
    }

    fn set_bluetooth_power(&self, enabled: bool) -> bool {
        spi::set_bluetooth_power(enabled)
    }

    fn focus_snapshot(&self) -> FocusSnapshot {
        telemetry::focus_snapshot()
    }

    fn session_snapshot(&self) -> SessionSnapshot {
        telemetry::session_snapshot()
    }

    fn wifi_snapshot(&self) -> WifiSnapshot {
        telemetry::wifi_snapshot()
    }

    fn now_playing_snapshot(&self) -> NowPlayingSnapshot {
        nowplaying::now_playing_snapshot()
    }

    fn send_media_command(&self, cmd: MediaCommand) -> bool {
        nowplaying::send_media_command(cmd)
    }

    fn seek_media(&self, seconds: f64) -> bool {
        nowplaying::seek_media(seconds)
    }

    fn calendar_snapshot(&self) -> gary_types::CalendarSnapshot {
        calendar::calendar_snapshot()
    }

    fn calendar_list(&self) -> Result<Vec<gary_types::CalendarInfo>, String> {
        calendar::calendar_list()
    }

    fn calendar_events(
        &self,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<Vec<gary_types::CalendarEvent>, String> {
        calendar::calendar_events(start_ms, end_ms)
    }

    fn pick_color(&self) -> Result<Option<String>, String> {
        colorpicker::pick_color()
    }

    fn tray_snapshot(&self) -> gary_types::TraySnapshot {
        tray::tray_snapshot()
    }

    fn tray_press(&self, id: &str, opts: &gary_types::TrayPressOptions) -> Result<bool, String> {
        tray::tray_press(id, opts)
    }

    fn set_hyperkey(&self, spec: Option<gary_types::HyperKeySpec>) -> Result<(), String> {
        hyperkey::set_hyperkey(spec)
    }

    fn power_action(&self, action: PowerAction) -> Result<(), String> {
        power::power_action(action)
    }

    fn set_stay_awake(&self, mode: AwakeMode) -> Result<(), String> {
        power::set_stay_awake(mode)
    }

    fn paste_into_frontmost(&self) -> Result<PasteResult, String> {
        power::paste_into_frontmost()
    }

    fn post_notification(&self, post: &NotificationPost) -> Result<(), String> {
        telemetry::post_notification(post)
    }

    fn get_wallpapers(&self) -> Vec<WallpaperInfo> {
        wallpaper::get_wallpapers()
    }

    fn set_wallpaper(&self, path: &str, display: Option<&DisplayId>) -> Result<(), String> {
        wallpaper::set_wallpaper(path, display)
    }

    fn sample_wallpaper_band(&self, display: &DisplayId) -> Option<Rgba> {
        wallpaper::sample_wallpaper_band(display)
    }

    fn vision_read_text(&self, image_path: &str) -> Result<String, String> {
        vision::read_text(image_path)
    }

    fn vision_read_codes(&self, image_path: &str) -> Result<Vec<BarcodeResult>, String> {
        vision::read_codes(image_path)
    }
}
