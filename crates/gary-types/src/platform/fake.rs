//! Deterministic in-memory [`Platform`] + [`PermissionsPort`] for hermetic tests.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use crate::color::Rgba;
use crate::geometry::{DisplayInfo, SurfaceLayer};
use crate::id::{DisplayId, Pid};
use crate::input::{Hotkey, HyperKeySpec};
use crate::invariant::{InvariantViolation, ensure};
use crate::permissions::{Permission, PermissionState, PermissionsPort};
use crate::platform::{
    AirPlayTarget, AppInfo, AppsSnapshot, AudioDeviceState, AudioDeviceSummary, AudioScope,
    AudioSnapshot, AwakeMode, BarcodeResult, BatterySnapshot, BluetoothDevice, BluetoothSnapshot,
    CalendarEvent, CalendarInfo, CalendarSnapshot, CapabilityProbe, ClipboardSnapshot,
    DiagnosticsSnapshot, DockEdge, Equalizer, FocusSnapshot, InstalledApp, MediaCommand,
    NotificationPost, PasteResult, Platform, PowerAction, RasterImage, ScreenArea,
    ScreenCaptureOptions, ScreenRecordOptions, SystemSnapshot, TrayItem, TrayPressOptions,
    TraySnapshot, WallpaperInfo, WifiNetwork, WifiSnapshot,
};

pub use super::fake_mutations::FakeMutation;

struct Inner {
    displays: Vec<DisplayInfo>,
    clipboard: Option<String>,
    clipboard_count: isize,
    brightness: f32,
    menubar_hidden: bool,
    dock_autohide: bool,
    dock_reserve: Option<(DockEdge, f64)>,
    audio_volume: f32,
    audio_muted: bool,
    bluetooth_power: bool,
    wallpaper_path: Option<String>,
    wallpaper_band_avg: Rgba,
    battery: BatterySnapshot,
    permissions: BTreeMap<Permission, PermissionState>,
    auto_grant_on_request: bool,
    global_hotkeys: BTreeSet<Hotkey>,
    global_hotkey_callback: Option<Arc<dyn Fn(Hotkey) + Send + Sync>>,
    mutations: Vec<FakeMutation>,
}

/// Hermetic in-memory fake implementing both [`Platform`] and [`PermissionsPort`].
pub struct FakePlatform {
    inner: Mutex<Inner>,
}

impl Default for FakePlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl FakePlatform {
    #[must_use]
    pub fn new() -> Self {
        let mut permissions = BTreeMap::new();
        for p in Permission::ALL {
            permissions.insert(p, PermissionState::NotDetermined);
        }
        Self {
            inner: Mutex::new(Inner {
                displays: Vec::new(),
                clipboard: None,
                clipboard_count: 0,
                brightness: 0.75,
                menubar_hidden: false,
                dock_autohide: false,
                dock_reserve: None,
                audio_volume: 0.5,
                audio_muted: false,
                bluetooth_power: true,
                wallpaper_path: Some("/System/Library/Desktop Pictures/Solid.png".to_owned()),
                wallpaper_band_avg: Rgba::from_u8(24, 24, 28, 255),
                battery: BatterySnapshot {
                    present: true,
                    percent: Some(88.0),
                    charging: false,
                    source: "battery".to_owned(),
                },
                permissions,
                auto_grant_on_request: true,
                global_hotkeys: BTreeSet::new(),
                global_hotkey_callback: None,
                mutations: Vec::new(),
            }),
        }
    }

    pub fn set_displays(&self, displays: Vec<DisplayInfo>) {
        if let Ok(mut g) = self.inner.lock() {
            g.displays = displays;
        }
    }

    #[must_use]
    pub fn global_hotkeys(&self) -> BTreeSet<Hotkey> {
        self.inner
            .lock()
            .map(|g| g.global_hotkeys.clone())
            .unwrap_or_default()
    }

    pub fn trigger_global_hotkey(&self, hotkey: Hotkey) -> bool {
        let cb = self.inner.lock().ok().and_then(|g| {
            if g.global_hotkeys.contains(&hotkey) {
                g.global_hotkey_callback.clone()
            } else {
                None
            }
        });
        if let Some(cb) = cb {
            cb(hotkey);
            true
        } else {
            false
        }
    }

    fn record(&self, mutation: FakeMutation) {
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(mutation);
        }
    }

    /// Verifies mutable fake state stays within the value ranges the platform promises.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let g = self
            .inner
            .lock()
            .map_err(|_| InvariantViolation::new("FakePlatform", "state lock poisoned"))?;
        ensure(
            g.brightness.is_finite() && (0.0..=1.0).contains(&g.brightness),
            "FakePlatform",
            || format!("brightness {} out of range 0..=1", g.brightness),
        )?;
        ensure(
            g.audio_volume.is_finite() && (0.0..=1.0).contains(&g.audio_volume),
            "FakePlatform",
            || format!("audio volume {} out of range 0..=1", g.audio_volume),
        )?;
        ensure(g.clipboard_count >= 0, "FakePlatform", || {
            format!("negative clipboard count {}", g.clipboard_count)
        })?;
        ensure(
            g.permissions.len() == Permission::ALL.len()
                && Permission::ALL
                    .iter()
                    .all(|perm| g.permissions.contains_key(perm)),
            "FakePlatform",
            || "permissions map does not cover Permission::ALL".into(),
        )?;
        Ok(())
    }

    #[must_use]
    pub fn take_mutations(&self) -> Vec<FakeMutation> {
        self.inner
            .lock()
            .map(|mut g| std::mem::take(&mut g.mutations))
            .unwrap_or_default()
    }
}

impl PermissionsPort for FakePlatform {
    fn check(&self, perm: Permission) -> PermissionState {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.permissions.get(&perm).copied())
            .unwrap_or(PermissionState::NotDetermined)
    }

    fn request(&self, perm: Permission) -> PermissionState {
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::RequestPermission(perm));
            if g.auto_grant_on_request {
                g.permissions.insert(perm, PermissionState::Granted);
                return PermissionState::Granted;
            }
            return g
                .permissions
                .get(&perm)
                .copied()
                .unwrap_or(PermissionState::Denied);
        }
        PermissionState::Unavailable
    }

    fn open_settings(&self, perm: Option<Permission>) -> bool {
        self.record(FakeMutation::OpenSettings(perm));
        true
    }
}

impl Platform for FakePlatform {
    fn permissions(&self) -> &dyn PermissionsPort {
        self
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
        self.inner
            .lock()
            .map(|g| g.displays.clone())
            .unwrap_or_default()
    }

    fn read_clipboard_text(&self) -> Option<String> {
        self.inner.lock().ok().and_then(|g| g.clipboard.clone())
    }

    fn write_clipboard_text(&self, text: &str) -> bool {
        if let Ok(mut g) = self.inner.lock() {
            g.clipboard = Some(text.to_owned());
            g.clipboard_count += 1;
            g.mutations
                .push(FakeMutation::WriteClipboard(text.to_owned()));
            return true;
        }
        false
    }

    fn clipboard_snapshot(&self) -> ClipboardSnapshot {
        self.inner
            .lock()
            .map(|g| ClipboardSnapshot {
                count: g.clipboard_count,
                has_text: g.clipboard.is_some(),
                ..ClipboardSnapshot::default()
            })
            .unwrap_or_default()
    }

    fn get_brightness(&self, _display: Option<&DisplayId>) -> Option<f32> {
        self.inner.lock().ok().map(|g| g.brightness)
    }

    fn set_brightness(&self, display: Option<&DisplayId>, level: f32) -> bool {
        if let Ok(mut g) = self.inner.lock() {
            let clamped = level.clamp(0.0, 1.0);
            g.brightness = clamped;
            g.mutations
                .push(FakeMutation::SetBrightness(display.cloned(), clamped));
            return true;
        }
        false
    }

    fn set_menubar_hidden(&self, hidden: bool) -> bool {
        if let Ok(mut g) = self.inner.lock() {
            g.menubar_hidden = hidden;
            g.mutations.push(FakeMutation::SetMenuBarHidden(hidden));
            return true;
        }
        false
    }

    fn get_dock_autohide(&self) -> Option<bool> {
        self.inner.lock().ok().map(|g| g.dock_autohide)
    }

    fn set_dock_autohide(&self, enabled: bool) -> bool {
        if let Ok(mut g) = self.inner.lock() {
            g.dock_autohide = enabled;
            g.mutations.push(FakeMutation::SetDockAutoHide(enabled));
            return true;
        }
        false
    }

    fn set_dock_reserve(&self, reserve: Option<(DockEdge, f64)>) -> bool {
        if let Ok(mut g) = self.inner.lock() {
            g.dock_reserve = reserve;
            g.mutations.push(FakeMutation::SetDockReserve(reserve));
            return true;
        }
        false
    }

    fn rasterize_symbol(&self, name: &str, point_size: f64, scale: usize) -> Option<RasterImage> {
        fake_raster(!name.is_empty(), point_size, scale, 128, 255)
    }

    fn rasterize_app_icon(
        &self,
        app_path: &std::path::Path,
        point_size: f64,
        scale: usize,
    ) -> Option<RasterImage> {
        fake_raster(
            !app_path.as_os_str().is_empty(),
            point_size,
            scale,
            512,
            200,
        )
    }

    fn system_snapshot(&self) -> SystemSnapshot {
        SystemSnapshot {
            load_1m: 0.5,
            load_5m: 0.4,
            load_15m: 0.3,
            cpu_count: 8,
        }
    }

    fn diagnostics(&self) -> DiagnosticsSnapshot {
        let count = self.inner.lock().map(|g| g.displays.len()).unwrap_or(0);
        DiagnosticsSnapshot {
            features: vec![CapabilityProbe {
                feature: "fake-platform".to_owned(),
                available: true,
            }],
            vision_available: true,
            symbols_available: true,
            display_count: count,
        }
    }

    fn battery_snapshot(&self) -> BatterySnapshot {
        self.inner
            .lock()
            .map(|g| g.battery.clone())
            .unwrap_or_default()
    }

    fn apps_snapshot(&self) -> AppsSnapshot {
        let finder = AppInfo {
            app: Some("com.apple.finder".to_owned()),
            name: "Finder".to_owned(),
            pid: 500,
            path: Some("/System/Library/CoreServices/Finder.app".to_owned()),
            active: true,
            hidden: false,
        };
        AppsSnapshot {
            frontmost: Some(finder.clone()),
            running: vec![finder],
        }
    }

    fn installed_apps(&self) -> Vec<InstalledApp> {
        vec![InstalledApp {
            name: "Finder".to_owned(),
            path: "/System/Library/CoreServices/Finder.app".to_owned(),
            app: Some("com.apple.finder".to_owned()),
        }]
    }

    fn launch_app(&self, app: &str) -> Result<AppInfo, String> {
        self.record(FakeMutation::LaunchApp(app.to_owned()));
        Ok(AppInfo {
            app: Some(app.to_owned()),
            name: app.to_owned(),
            pid: 700,
            path: None,
            active: true,
            hidden: false,
        })
    }

    fn activate_app(&self, app: &str) -> Result<AppInfo, String> {
        self.record(FakeMutation::ActivateApp(app.to_owned()));
        Ok(AppInfo {
            app: Some(app.to_owned()),
            name: app.to_owned(),
            pid: 700,
            path: None,
            active: true,
            hidden: false,
        })
    }

    fn quit_app(&self, app: &str) -> usize {
        self.record(FakeMutation::QuitApp(app.to_owned()));
        1
    }

    fn restore_app_focus(&self, pid: Pid) -> bool {
        self.record(FakeMutation::RestoreAppFocus(pid));
        true
    }

    fn audio_snapshot(&self) -> AudioSnapshot {
        let (vol, muted) = self
            .inner
            .lock()
            .map(|g| (g.audio_volume, g.audio_muted))
            .unwrap_or((0.5, false));
        AudioSnapshot {
            devices: vec![AudioDeviceSummary {
                id: "builtin-out".to_owned(),
                name: "MacBook Pro Speakers".to_owned(),
                transport: "builtIn".to_owned(),
                output: true,
                input: false,
            }],
            output: Some(AudioDeviceState {
                id: "builtin-out".to_owned(),
                name: "MacBook Pro Speakers".to_owned(),
                transport: "builtIn".to_owned(),
                volume: Some(vol),
                muted: Some(muted),
            }),
            input: None,
            microphone: Vec::new(),
            apps: Vec::new(),
            equalizer: None,
        }
    }

    fn set_audio_volume(&self, scope: AudioScope, volume: f32) -> bool {
        if let Ok(mut g) = self.inner.lock() {
            let clamped = volume.clamp(0.0, 1.0);
            g.audio_volume = clamped;
            g.mutations
                .push(FakeMutation::SetAudioVolume(scope, clamped));
            return true;
        }
        false
    }

    fn set_audio_muted(&self, scope: AudioScope, muted: bool) -> bool {
        if let Ok(mut g) = self.inner.lock() {
            g.audio_muted = muted;
            g.mutations.push(FakeMutation::SetAudioMuted(scope, muted));
            return true;
        }
        false
    }

    fn set_default_audio_device(&self, scope: AudioScope, device_id: &str) -> bool {
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::SetDefaultAudioDevice(
                scope,
                device_id.to_owned(),
            ));
            return true;
        }
        false
    }

    fn bluetooth_snapshot(&self) -> BluetoothSnapshot {
        let power = self.inner.lock().ok().map(|g| g.bluetooth_power);
        BluetoothSnapshot {
            available: true,
            permission: "allowed".to_owned(),
            power,
            devices: vec![BluetoothDevice {
                address: "aa-bb-cc-dd-ee-ff".to_owned(),
                name: Some("AirPods Pro".to_owned()),
                connected: true,
                battery: Some(85),
            }],
            nearby: Vec::new(),
            missing: Vec::new(),
        }
    }

    fn set_bluetooth_power(&self, enabled: bool) -> bool {
        if let Ok(mut g) = self.inner.lock() {
            g.bluetooth_power = enabled;
            g.mutations.push(FakeMutation::SetBluetoothPower(enabled));
            return true;
        }
        false
    }

    fn focus_snapshot(&self) -> FocusSnapshot {
        FocusSnapshot {
            available: true,
            active: false,
            mode: None,
            name: None,
        }
    }

    fn wifi_snapshot(&self) -> WifiSnapshot {
        WifiSnapshot {
            powered: true,
            power: Some(true),
            available: true,
            location: "authorized".to_owned(),
            interface: Some("en0".to_owned()),
            connected: true,
            ssid: Some("GaryLab".to_owned()),
            bssid: Some("00:11:22:33:44:55".to_owned()),
            rssi: Some(-42),
            noise: Some(-90),
            channel: Some(36),
            transmit_rate: Some(866.0),
            networks: None,
        }
    }

    fn send_media_command(&self, cmd: MediaCommand) -> bool {
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::MediaCommand(cmd));
            return true;
        }
        false
    }

    fn power_action(&self, action: PowerAction) -> Result<(), String> {
        self.record(FakeMutation::PowerAction(action));
        Ok(())
    }

    fn set_stay_awake(&self, mode: AwakeMode) -> Result<(), String> {
        self.record(FakeMutation::StayAwake(mode));
        Ok(())
    }

    fn paste_into_frontmost(&self) -> Result<PasteResult, String> {
        self.record(FakeMutation::Paste);
        Ok(PasteResult {
            app: Some("com.apple.finder".to_owned()),
            name: Some("Finder".to_owned()),
        })
    }

    fn post_notification(&self, post: &NotificationPost) -> Result<(), String> {
        self.record(FakeMutation::PostNotification(post.clone()));
        Ok(())
    }

    fn get_wallpapers(&self) -> Vec<WallpaperInfo> {
        let path = self
            .inner
            .lock()
            .ok()
            .and_then(|g| g.wallpaper_path.clone());
        vec![WallpaperInfo {
            display: "display-0".to_owned(),
            path,
        }]
    }

    fn set_wallpaper(&self, path: &str, display: Option<&DisplayId>) -> Result<(), String> {
        if let Ok(mut g) = self.inner.lock() {
            g.wallpaper_path = Some(path.to_owned());
            g.mutations.push(FakeMutation::SetWallpaper(
                path.to_owned(),
                display.cloned(),
            ));
        }
        Ok(())
    }

    fn sample_wallpaper_band(&self, _display: &DisplayId) -> Option<Rgba> {
        self.inner.lock().ok().map(|g| g.wallpaper_band_avg)
    }

    fn vision_read_text(&self, image_path: &str) -> Result<String, String> {
        if image_path.is_empty() {
            return Err("empty image path".to_owned());
        }
        Ok("fake-ocr-text".to_owned())
    }

    fn vision_read_codes(&self, image_path: &str) -> Result<Vec<BarcodeResult>, String> {
        if image_path.is_empty() {
            return Err("empty image path".to_owned());
        }
        Ok(vec![BarcodeResult {
            symbology: "QR".to_owned(),
            payload: Some("https://gary.local".to_owned()),
        }])
    }

    fn seek_media(&self, seconds: f64) -> bool {
        self.record(FakeMutation::SeekMedia(seconds));
        seconds.is_finite() && seconds >= 0.0
    }

    fn calendar_snapshot(&self) -> CalendarSnapshot {
        CalendarSnapshot {
            available: true,
            reason: None,
            count: 1,
        }
    }

    fn calendar_list(&self) -> Result<Vec<CalendarInfo>, String> {
        Ok(vec![CalendarInfo {
            id: "fake-cal".to_owned(),
            title: "Work".to_owned(),
            color: "#3b82f6".to_owned(),
            source: "Local".to_owned(),
        }])
    }

    fn calendar_events(&self, start_ms: i64, end_ms: i64) -> Result<Vec<CalendarEvent>, String> {
        if end_ms < start_ms {
            return Ok(Vec::new());
        }
        Ok(vec![CalendarEvent {
            id: "evt-1".to_owned(),
            calendar: "fake-cal".to_owned(),
            title: "Standup".to_owned(),
            start_ms,
            end_ms: start_ms.saturating_add(1_800_000).min(end_ms),
            all_day: false,
            location: None,
            color: "#3b82f6".to_owned(),
        }])
    }

    fn pick_color(&self) -> Result<Option<String>, String> {
        self.record(FakeMutation::PickColor);
        Ok(Some("#3b82f6".to_owned()))
    }

    fn tray_snapshot(&self) -> TraySnapshot {
        TraySnapshot {
            available: true,
            reason: None,
            items: vec![TrayItem {
                id: "tray-1".to_owned(),
                app: "com.apple.controlcenter".to_owned(),
                name: "Control Center".to_owned(),
                pid: 100,
                title: Some("Control Center".to_owned()),
                description: None,
                x: 1200.0,
                y: 0.0,
                width: 24.0,
                height: 24.0,
                icon: None,
            }],
        }
    }

    fn tray_press(&self, id: &str, opts: &TrayPressOptions) -> Result<bool, String> {
        self.record(FakeMutation::TrayPress(id.to_owned(), opts.clone()));
        Ok(id == "tray-1")
    }

    fn set_hyperkey(&self, spec: Option<HyperKeySpec>) -> Result<(), String> {
        self.record(FakeMutation::SetHyperKey(spec));
        Ok(())
    }

    fn set_global_hotkeys(
        &self,
        hotkeys: BTreeSet<Hotkey>,
        on_press: Option<Arc<dyn Fn(Hotkey) + Send + Sync>>,
    ) -> Result<(), String> {
        let Ok(mut g) = self.inner.lock() else {
            return Err("lock poisoned".to_owned());
        };
        g.global_hotkeys = hotkeys.clone();
        g.global_hotkey_callback = if hotkeys.is_empty() { None } else { on_press };
        g.mutations.push(FakeMutation::SetGlobalHotkeys(hotkeys));
        Ok(())
    }

    fn set_app_volume(&self, pid: i32, volume: f32) -> Result<(), String> {
        self.record(FakeMutation::SetAppVolume(pid, volume));
        Ok(())
    }

    fn set_equalizer(&self, eq: Option<Equalizer>) -> Result<(), String> {
        if let Some(ref e) = eq {
            e.validate()?;
        }
        self.record(FakeMutation::SetEqualizer(eq));
        Ok(())
    }

    fn airplay_targets(&self) -> Result<Vec<AirPlayTarget>, String> {
        Ok(vec![AirPlayTarget {
            name: "Living Room".to_owned(),
            selected: false,
        }])
    }

    fn select_airplay(&self, name: &str) -> Result<(), String> {
        self.record(FakeMutation::SelectAirPlay(name.to_owned()));
        Ok(())
    }

    fn wifi_set_power(&self, enabled: bool) -> Result<(), String> {
        self.record(FakeMutation::WifiSetPower(enabled));
        Ok(())
    }

    fn wifi_scan(&self) -> Result<Vec<WifiNetwork>, String> {
        Ok(vec![WifiNetwork {
            ssid: Some("GaryLab".to_owned()),
            bssid: Some("00:11:22:33:44:55".to_owned()),
            rssi: -42,
            noise: -90,
            channel: Some(36),
            secure: true,
            known: true,
        }])
    }

    fn wifi_join(&self, ssid: &str, password: Option<&str>) -> Result<String, String> {
        self.record(FakeMutation::WifiJoin(
            ssid.to_owned(),
            password.map(ToOwned::to_owned),
        ));
        Ok("joined".to_owned())
    }

    fn wifi_forget(&self, ssid: &str) -> Result<String, String> {
        self.record(FakeMutation::WifiForget(ssid.to_owned()));
        Ok("forgotten".to_owned())
    }

    fn wifi_request_location(&self) -> Result<String, String> {
        Ok("authorized".to_owned())
    }

    fn bluetooth_connect(&self, address: &str) -> Result<String, String> {
        self.record(FakeMutation::BluetoothConnect(address.to_owned()));
        Ok("connected".to_owned())
    }

    fn bluetooth_disconnect(&self, address: &str) -> Result<String, String> {
        self.record(FakeMutation::BluetoothDisconnect(address.to_owned()));
        Ok("disconnected".to_owned())
    }

    fn bluetooth_pair(&self, address: &str) -> Result<String, String> {
        self.record(FakeMutation::BluetoothPair(address.to_owned()));
        Ok("paired".to_owned())
    }

    fn bluetooth_discover(&self, holder: &str, on: bool) -> Result<(), String> {
        self.record(FakeMutation::BluetoothDiscover(holder.to_owned(), on));
        Ok(())
    }

    fn bluetooth_request_access(&self) -> Result<String, String> {
        Ok("allowed".to_owned())
    }

    fn screen_select(&self) -> Result<Option<ScreenArea>, String> {
        Ok(Some(ScreenArea::Region {
            x: 10.0,
            y: 20.0,
            width: 200.0,
            height: 150.0,
        }))
    }

    fn screen_capture(
        &self,
        area: ScreenArea,
        opts: ScreenCaptureOptions,
    ) -> Result<String, String> {
        area.validate()?;
        let out = opts
            .path
            .clone()
            .unwrap_or_else(|| "/tmp/fake-capture.png".to_owned());
        self.record(FakeMutation::ScreenCapture(area, opts));
        Ok(out)
    }

    fn screen_record(
        &self,
        holder: &str,
        area: ScreenArea,
        path: String,
        opts: ScreenRecordOptions,
    ) -> Result<String, String> {
        area.validate()?;
        self.record(FakeMutation::ScreenRecord(
            holder.to_owned(),
            area,
            path.clone(),
            opts,
        ));
        Ok(path)
    }

    fn screen_stop_recording(&self, holder: &str) -> Result<Option<String>, String> {
        self.record(FakeMutation::ScreenStopRecording(holder.to_owned()));
        Ok(Some("/tmp/fake-recording.mov".to_owned()))
    }

    fn stop_plugin_resources(&self, holder: &str) {
        self.record(FakeMutation::StopPluginResources(holder.to_owned()));
    }

    fn write_clipboard_image(&self, path: &std::path::Path) -> Result<isize, String> {
        let Ok(mut g) = self.inner.lock() else {
            return Err("lock poisoned".to_owned());
        };
        g.clipboard_count += 1;
        let count = g.clipboard_count;
        g.mutations.push(FakeMutation::WriteClipboardImage(
            path.display().to_string(),
        ));
        Ok(count)
    }

    fn write_clipboard_files(&self, paths: &[std::path::PathBuf]) -> Result<isize, String> {
        let Ok(mut g) = self.inner.lock() else {
            return Err("lock poisoned".to_owned());
        };
        g.clipboard_count += 1;
        let count = g.clipboard_count;
        g.mutations.push(FakeMutation::WriteClipboardFiles(
            paths.iter().map(|p| p.display().to_string()).collect(),
        ));
        Ok(count)
    }
}

fn fake_raster(
    valid: bool,
    point_size: f64,
    scale: usize,
    max_side: u32,
    shade: u8,
) -> Option<RasterImage> {
    if !valid || !point_size.is_finite() || point_size <= 0.0 || scale == 0 {
        return None;
    }
    let side = ((point_size * scale as f64).ceil() as u32).clamp(1, max_side);
    Some(RasterImage {
        width: side,
        height: side,
        rgba: vec![shade; (side * side * 4) as usize],
    })
}
