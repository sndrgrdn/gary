//! Single macOS 27.3 Apple Silicon implementation of [`gary_types::Platform`].

use gary_types::{
    AudioScope, AudioSnapshot, AwakeMode, BatterySnapshot, BluetoothSnapshot, BrightnessDisplay,
    BrightnessSnapshot, DiagnosticsSnapshot, DisplayId, DisplayInfo, DockEdge, FocusSnapshot,
    InstalledApp, MediaCommand, MediaKey, NowPlayingSnapshot, PermissionsPort, Pid, Platform,
    PowerAction, RasterImage, Rgba, SurfaceLayer, WifiSnapshot,
};

use crate::permissions::MacosPermissions;
use crate::{
    airplay, apps, audio, battery, bluetooth, calendar, camera, display, hyperkey, imageio,
    mediakeys, nowplaying, power, spi, symbols, telemetry, wallpaper, wifi,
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

    fn resolve_cg_display_id(display: Option<&DisplayId>) -> Option<u32> {
        match display {
            Some(id) => display::parse_cg_id(id),
            None => Some(display::main_display_cg_id()),
        }
    }
}

fn build_brightness_snapshot(
    displays: &[DisplayInfo],
    mut is_builtin: impl FnMut(u32) -> bool,
    mut read_brightness: impl FnMut(u32) -> Option<f32>,
) -> BrightnessSnapshot {
    let displays = displays
        .iter()
        .map(|d| {
            let cg_id = display::parse_cg_id(&d.id);
            let builtin = cg_id.is_some_and(&mut is_builtin);
            let brightness = cg_id.and_then(&mut read_brightness);
            BrightnessDisplay {
                id: d.id.to_string(),
                builtin,
                brightness,
            }
        })
        .collect();
    BrightnessSnapshot { displays }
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

    fn get_brightness(&self, display: Option<&DisplayId>) -> Option<f32> {
        spi::get_builtin_brightness(Self::resolve_cg_display_id(display)?)
    }

    fn set_brightness(&self, display: Option<&DisplayId>, level: f32) -> bool {
        Self::resolve_cg_display_id(display)
            .is_some_and(|cg_id| spi::set_builtin_brightness(cg_id, level))
    }

    fn brightness_snapshot(&self) -> BrightnessSnapshot {
        let displays = display::snapshot_displays();
        build_brightness_snapshot(
            &displays,
            display::display_is_builtin,
            spi::get_builtin_brightness,
        )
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

    fn rasterize_symbol(&self, name: &str, point_size: f64, scale: usize) -> Option<RasterImage> {
        symbols::rasterize_sf_symbol(name, point_size, scale)
    }

    fn installed_apps(&self) -> Vec<InstalledApp> {
        apps::scan_installed_apps()
    }

    fn rasterize_app_icon(
        &self,
        app_path: &str,
        point_size: f64,
        scale: usize,
    ) -> Option<RasterImage> {
        symbols::rasterize_app_icon(app_path, point_size, scale)
    }

    fn reveal_in_finder(&self, path: &str) -> Result<(), String> {
        apps::reveal_in_finder(path)
    }

    fn write_clipboard_text(&self, text: &str) -> bool {
        apps::write_clipboard_text(text)
    }

    fn read_clipboard_text(&self) -> Option<String> {
        apps::read_clipboard_text()
    }

    fn local_utc_offset_secs(&self) -> i32 {
        telemetry::local_utc_offset_secs()
    }

    fn diagnostics(&self) -> DiagnosticsSnapshot {
        DiagnosticsSnapshot {
            features: spi::probe_capabilities(),
            symbols_available: symbols::rasterize_sf_symbol("battery.100", 14.0, 2).is_some(),
            display_count: display::snapshot_displays().len(),
        }
    }

    fn battery_snapshot(&self) -> BatterySnapshot {
        battery::battery_snapshot()
    }

    fn activate_app(&self, app: &str) -> Result<(), String> {
        apps::activate_app(app)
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

    fn set_equalizer(&self, eq: Option<gary_types::Equalizer>) -> Result<(), String> {
        crate::equalizer::set_equalizer(eq)
    }

    fn current_equalizer(&self) -> Option<gary_types::Equalizer> {
        crate::equalizer::current_equalizer()
    }

    fn bluetooth_snapshot(&self) -> BluetoothSnapshot {
        bluetooth::bluetooth_snapshot()
    }

    fn set_bluetooth_power(&self, enabled: bool) -> bool {
        bluetooth::set_bluetooth_power(enabled)
    }

    fn focus_snapshot(&self) -> FocusSnapshot {
        telemetry::focus_snapshot()
    }

    fn wifi_snapshot(&self) -> WifiSnapshot {
        wifi::wifi_snapshot()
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

    fn set_hyperkey(&self, spec: Option<gary_types::HyperKeySpec>) -> Result<(), String> {
        hyperkey::set_hyperkey(spec)
    }

    fn set_global_hotkeys(
        &self,
        keys: std::collections::BTreeSet<gary_types::Hotkey>,
        on_press: Option<std::sync::Arc<dyn Fn(gary_types::Hotkey) + Send + Sync>>,
    ) -> Result<(), String> {
        hyperkey::set_global_hotkeys(keys, on_press)
    }

    fn set_media_key_claims(
        &self,
        keys: std::collections::BTreeSet<MediaKey>,
        on_event: Option<std::sync::Arc<dyn Fn(gary_types::MediaKeyEvent) + Send + Sync>>,
    ) -> Result<(), String> {
        mediakeys::set_media_key_claims(keys, on_event)
    }

    fn power_action(&self, action: PowerAction) -> Result<(), String> {
        power::power_action(action)
    }

    fn stay_awake_mode(&self) -> AwakeMode {
        power::stay_awake_mode()
    }

    fn set_stay_awake(&self, mode: AwakeMode) -> Result<(), String> {
        power::set_stay_awake(mode)
    }

    fn sample_wallpaper_band(&self, display: &DisplayId) -> Option<Rgba> {
        wallpaper::sample_wallpaper_band(display)
    }

    fn set_wallpaper(&self, path: &str) -> Result<(), String> {
        wallpaper::set_wallpaper(path)
    }

    fn sync_wallpaper_displays(&self) {
        crate::desktop_wallpaper::sync_wallpaper_displays();
    }

    fn trim_memory(&self) {
        crate::trim_malloc_memory();
    }

    fn push_capabilities(&self) -> u32 {
        crate::feed_wake::push_capabilities()
    }

    fn set_feed_wake(
        &self,
        wake: Option<std::sync::Arc<dyn Fn(gary_types::CapabilityName) + Send + Sync>>,
    ) {
        crate::feed_wake::set_feed_wake(wake);
    }

    fn set_panel_open(&self, cap: gary_types::CapabilityName, open: bool) {
        crate::feed_wake::set_panel_open(cap, open);
    }

    fn watch_directory(
        &self,
        dir: &std::path::Path,
        on_change: std::sync::Arc<dyn Fn() + Send + Sync>,
    ) -> Option<Box<dyn Send>> {
        let handle = crate::kqueue_watch::watch_dir_shared(vec![dir.to_path_buf()], move || {
            on_change();
        })?;
        Some(Box::new(handle))
    }

    fn cached_thumbnail_path(
        &self,
        src: &std::path::Path,
        max_side_px: u32,
        jpeg_quality: Option<f32>,
    ) -> Option<std::path::PathBuf> {
        crate::thumb_cache::cached_thumbnail_path(src, max_side_px, jpeg_quality)
    }

    fn airplay_targets(&self) -> Result<Vec<gary_types::AirPlayTarget>, String> {
        airplay::airplay_targets()
    }

    fn select_airplay(&self, name: &str) -> Result<(), String> {
        airplay::select_airplay(name)
    }

    fn wifi_set_power(&self, enabled: bool) -> Result<(), String> {
        wifi::wifi_set_power(enabled)
    }

    fn wifi_scan(&self) -> Result<Vec<gary_types::WifiNetwork>, String> {
        wifi::wifi_scan()
    }

    fn wifi_join(&self, ssid: &str, password: Option<&str>) -> Result<String, String> {
        wifi::wifi_join(ssid, password)
    }

    fn wifi_forget(&self, ssid: &str) -> Result<String, String> {
        wifi::wifi_forget(ssid)
    }

    fn wifi_request_location(&self) -> Result<String, String> {
        wifi::wifi_request_location()
    }

    fn bluetooth_connect(&self, address: &str) -> Result<String, String> {
        bluetooth::bluetooth_connect(address)
    }

    fn bluetooth_disconnect(&self, address: &str) -> Result<String, String> {
        bluetooth::bluetooth_disconnect(address)
    }

    fn bluetooth_pair(&self, address: &str) -> Result<String, String> {
        bluetooth::bluetooth_pair(address)
    }

    fn bluetooth_discover(&self, holder: &str, on: bool) -> Result<(), String> {
        bluetooth::bluetooth_discover(holder, on)
    }

    fn bluetooth_request_access(&self) -> Result<String, String> {
        bluetooth::bluetooth_request_access()
    }

    fn stop_plugin_resources(&self, holder: &str) {
        bluetooth::stop_discovery(holder);
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        apps::open_url(url)
    }

    fn paste_text(&self, text: &str) -> bool {
        apps::paste_text(text)
    }

    fn write_clipboard_image_png(&self, rgba: &[u8], width: u32, height: u32) -> bool {
        apps::write_clipboard_image_png(rgba, width, height)
    }

    fn save_image_png(
        &self,
        path: &std::path::Path,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        imageio::save_rgba_png(path, rgba, width, height)
    }

    fn calendar_snapshot(&self) -> gary_types::CalendarSnapshot {
        calendar::calendar_snapshot()
    }

    fn camera_devices(&self) -> Vec<gary_types::CameraDevice> {
        camera::camera_devices()
    }

    fn camera_system_effects(&self, device_id: Option<&str>) -> gary_types::CameraSystemEffects {
        camera::camera_system_effects(device_id)
    }

    fn set_camera_center_stage(&self, enabled: bool) -> bool {
        camera::set_camera_center_stage(enabled)
    }

    fn show_camera_video_effects(&self) -> bool {
        camera::show_camera_video_effects()
    }

    fn start_camera_capture(
        &self,
        device_id: Option<&str>,
        resolution: gary_types::CameraResolution,
        on_frame: std::sync::Arc<dyn Fn(gary_types::CameraFrame) + Send + Sync>,
        _on_error: std::sync::Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Box<dyn Send>, String> {
        camera::start_camera_capture(device_id, resolution, on_frame)
            .map(|h| Box::new(h) as Box<dyn Send>)
    }
}
