//! Single macOS 27.3 Apple Silicon implementation of [`gary_types::Platform`].

use gary_types::{
    AppInfo, AppsSnapshot, AudioScope, AudioSnapshot, AwakeMode, BarcodeResult, BatterySnapshot,
    BluetoothSnapshot, BrightnessDisplay, BrightnessSnapshot, ClipboardSnapshot,
    DiagnosticsSnapshot, DisplayId, DisplayInfo, DockEdge, DockSnapshot, FocusSnapshot,
    InstalledApp, MediaCommand, MediaKey, NotificationPost, NowPlayingSnapshot, PasteResult,
    PermissionsPort, Pid, Platform, PowerAction, RasterImage, Rgba, SessionSnapshot, SurfaceLayer,
    SystemSnapshot, WallpaperInfo, WifiSnapshot,
};

use crate::permissions::MacosPermissions;
use crate::{
    apps, audio, audio_taps, battery, bluetooth, calendar, clipboard, colorpicker, display,
    hotkeys, hyperkey, mediakeys, nowplaying, power, screen_capture, spi, symbols, system,
    telemetry, tray, vision, wallpaper, wifi,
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
                control: brightness.map(|_| "displayservices".to_owned()),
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

    fn dock_snapshot(&self) -> DockSnapshot {
        DockSnapshot {
            autohide: spi::get_dock_autohide().unwrap_or(false),
            rect: spi::get_dock_rect().map(|(r, _, _)| r),
        }
    }

    fn rasterize_symbol(&self, name: &str, point_size: f64, scale: usize) -> Option<RasterImage> {
        symbols::rasterize_sf_symbol(name, point_size, scale)
    }

    fn rasterize_app_icon(
        &self,
        app_path: &std::path::Path,
        point_size: f64,
        scale: usize,
    ) -> Option<RasterImage> {
        apps::rasterize_app_icon(app_path, point_size, scale)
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
        bluetooth::bluetooth_snapshot()
    }

    fn set_bluetooth_power(&self, enabled: bool) -> bool {
        bluetooth::set_bluetooth_power(enabled)
    }

    fn focus_snapshot(&self) -> FocusSnapshot {
        telemetry::focus_snapshot()
    }

    fn session_snapshot(&self) -> SessionSnapshot {
        telemetry::session_snapshot()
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

    fn set_global_hotkeys(
        &self,
        keys: std::collections::BTreeSet<gary_types::Hotkey>,
        on_press: Option<std::sync::Arc<dyn Fn(gary_types::Hotkey) + Send + Sync>>,
    ) -> Result<(), String> {
        hotkeys::set_global_hotkeys(keys, on_press)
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

    fn set_app_volume(&self, pid: i32, volume: f32) -> Result<(), String> {
        audio_taps::set_app_volume(pid, volume)
    }

    fn set_equalizer(&self, eq: Option<gary_types::Equalizer>) -> Result<(), String> {
        audio_taps::set_equalizer(eq)
    }

    fn airplay_targets(&self) -> Result<Vec<gary_types::AirPlayTarget>, String> {
        audio_taps::airplay_targets()
    }

    fn select_airplay(&self, name: &str) -> Result<(), String> {
        audio_taps::select_airplay(name)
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

    fn screen_select(&self) -> Result<Option<gary_types::ScreenArea>, String> {
        screen_capture::screen_select()
    }

    fn screen_capture(
        &self,
        area: gary_types::ScreenArea,
        opts: gary_types::ScreenCaptureOptions,
    ) -> Result<String, String> {
        screen_capture::screen_capture(area, opts)
    }

    fn screen_record(
        &self,
        holder: &str,
        area: gary_types::ScreenArea,
        path: String,
        opts: gary_types::ScreenRecordOptions,
    ) -> Result<String, String> {
        screen_capture::screen_record(holder, area, path, opts)
    }

    fn screen_stop_recording(&self, holder: &str) -> Result<Option<String>, String> {
        screen_capture::screen_stop_recording(holder)
    }

    fn stop_plugin_resources(&self, holder: &str) {
        bluetooth::stop_discovery(holder);
        screen_capture::stop_recording(holder);
    }

    fn read_clipboard(&self) -> gary_types::ClipboardContents {
        clipboard::read_clipboard()
    }

    fn write_clipboard_text_concealed(&self, text: &str, concealed: bool) -> bool {
        clipboard::write_text_concealed(text, concealed)
    }

    fn write_clipboard_image(&self, path: &std::path::Path) -> Result<isize, String> {
        clipboard::write_image(path)
    }

    fn write_clipboard_files(&self, paths: &[std::path::PathBuf]) -> Result<isize, String> {
        clipboard::write_files(paths)
    }
}

#[cfg(test)]
mod tests {
    use gary_types::Rect;

    use super::*;

    fn test_display(id: &str, index: usize) -> DisplayInfo {
        DisplayInfo {
            id: DisplayId::parse(id).expect("valid display id"),
            index,
            frame: Rect::new(0.0, 0.0, 2560.0, 1440.0),
            band: 32.0,
            notch: None,
            refresh_rate: 60,
        }
    }

    #[test]
    fn brightness_snapshot_uses_builtin_predicate_in_clamshell_mode() {
        let displays = [test_display("cg-7", 0)];
        let snap = build_brightness_snapshot(&displays, |_| false, |_| None);
        assert_eq!(
            snap,
            BrightnessSnapshot {
                displays: vec![BrightnessDisplay {
                    id: "cg-7".to_owned(),
                    builtin: false,
                    brightness: None,
                    control: None,
                }],
            }
        );
    }

    #[test]
    fn brightness_snapshot_handles_external_primary_with_builtin_secondary() {
        let displays = [test_display("cg-20", 0), test_display("cg-1", 1)];
        let snap = build_brightness_snapshot(
            &displays,
            |cg_id| cg_id == 1,
            |cg_id| (cg_id == 1).then_some(0.65),
        );
        assert_eq!(
            snap,
            BrightnessSnapshot {
                displays: vec![
                    BrightnessDisplay {
                        id: "cg-20".to_owned(),
                        builtin: false,
                        brightness: None,
                        control: None,
                    },
                    BrightnessDisplay {
                        id: "cg-1".to_owned(),
                        builtin: true,
                        brightness: Some(0.65),
                        control: Some("displayservices".to_owned()),
                    },
                ],
            }
        );
    }

    #[test]
    fn brightness_snapshot_preserves_displayservices_for_apple_external_display() {
        let displays = [test_display("cg-33", 0)];
        let snap = build_brightness_snapshot(&displays, |_| false, |_| Some(0.8));
        assert_eq!(
            snap,
            BrightnessSnapshot {
                displays: vec![BrightnessDisplay {
                    id: "cg-33".to_owned(),
                    builtin: false,
                    brightness: Some(0.8),
                    control: Some("displayservices".to_owned()),
                }],
            }
        );
    }

    #[test]
    fn brightness_snapshot_skips_callbacks_for_non_cg_display_id() {
        let displays = [test_display("external-0", 0)];
        let mut builtin_queried = false;
        let mut brightness_queried = false;
        let snap = build_brightness_snapshot(
            &displays,
            |_| {
                builtin_queried = true;
                true
            },
            |_| {
                brightness_queried = true;
                Some(0.5)
            },
        );
        assert!(!builtin_queried);
        assert!(!brightness_queried);
        assert_eq!(
            snap,
            BrightnessSnapshot {
                displays: vec![BrightnessDisplay {
                    id: "external-0".to_owned(),
                    builtin: false,
                    brightness: None,
                    control: None,
                }],
            }
        );
    }

    #[test]
    fn resolve_cg_display_id_parses_explicit_id_and_rejects_malformed() {
        let explicit = DisplayId::parse("cg-42").expect("valid display id");
        let malformed = DisplayId::parse("external-1").expect("valid display id");
        assert_eq!(
            MacosPlatform::resolve_cg_display_id(Some(&explicit)),
            Some(42)
        );
        assert_eq!(MacosPlatform::resolve_cg_display_id(Some(&malformed)), None);
        assert_eq!(
            MacosPlatform::resolve_cg_display_id(None),
            Some(display::main_display_cg_id())
        );
    }
}
