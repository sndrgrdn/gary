//! Deterministic in-memory [`Platform`] + [`PermissionsPort`] for hermetic tests.

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::color::Rgba;
use crate::geometry::{DisplayInfo, SurfaceLayer};
use crate::id::{DisplayId, Pid};
use crate::input::HyperKeySpec;
use crate::permissions::{Permission, PermissionState, PermissionsPort};
use crate::platform::{
    AppInfo, AppsSnapshot, AudioDeviceState, AudioDeviceSummary, AudioScope, AudioSnapshot,
    AwakeMode, BarcodeResult, BatterySnapshot, BluetoothSnapshot, CalendarEvent, CalendarInfo,
    CalendarSnapshot, CapabilityProbe, ClipboardSnapshot, DiagnosticsSnapshot, DockEdge,
    DockSnapshot, FocusSnapshot, InstalledApp, MediaCommand, NotificationPost, NowPlayingSnapshot,
    PasteResult, Platform, PowerAction, RasterImage, SessionSnapshot, SystemSnapshot, TrayItem,
    TrayPressOptions, TraySnapshot, WallpaperInfo, WifiSnapshot,
};

/// Recorded host mutation observed on [`FakePlatform`].
#[derive(Debug, Clone, PartialEq)]
pub enum FakeMutation {
    WriteClipboard(String),
    SetBrightness(Option<DisplayId>, f32),
    SetMenuBarHidden(bool),
    SetDockAutoHide(bool),
    SetDockReserve(Option<(DockEdge, f64)>),
    RequestPermission(Permission),
    OpenSettings(Option<Permission>),
    LaunchApp(String),
    ActivateApp(String),
    QuitApp(String),
    RestoreAppFocus(Pid),
    SetAudioVolume(AudioScope, f32),
    SetAudioMuted(AudioScope, bool),
    SetDefaultAudioDevice(AudioScope, String),
    SetBluetoothPower(bool),
    MediaCommand(MediaCommand),
    PowerAction(PowerAction),
    StayAwake(AwakeMode),
    Paste,
    PostNotification(NotificationPost),
    SetWallpaper(String, Option<DisplayId>),
    SeekMedia(f64),
    PickColor,
    TrayPress(String, TrayPressOptions),
    SetHyperKey(Option<HyperKeySpec>),
}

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
                mutations: Vec::new(),
            }),
        }
    }

    pub fn set_displays(&self, displays: Vec<DisplayInfo>) {
        if let Ok(mut g) = self.inner.lock() {
            g.displays = displays;
        }
    }

    pub fn set_permission(&self, perm: Permission, state: PermissionState) {
        if let Ok(mut g) = self.inner.lock() {
            g.permissions.insert(perm, state);
        }
    }

    pub fn set_dock_autohide_initial(&self, enabled: bool) {
        if let Ok(mut g) = self.inner.lock() {
            g.dock_autohide = enabled;
        }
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
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::OpenSettings(perm));
        }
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

    fn dock_snapshot(&self) -> DockSnapshot {
        DockSnapshot {
            autohide: self.get_dock_autohide().unwrap_or(false),
            rect: None,
        }
    }

    fn rasterize_symbol(&self, name: &str, point_size: f64, scale: usize) -> Option<RasterImage> {
        if name.is_empty() || !point_size.is_finite() || point_size <= 0.0 || scale == 0 {
            return None;
        }
        let side = ((point_size * scale as f64).ceil() as u32).clamp(1, 128);
        Some(RasterImage {
            width: side,
            height: side,
            rgba: vec![255u8; (side * side * 4) as usize],
        })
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
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::LaunchApp(app.to_owned()));
        }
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
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::ActivateApp(app.to_owned()));
        }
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
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::QuitApp(app.to_owned()));
        }
        1
    }

    fn restore_app_focus(&self, pid: Pid) -> bool {
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::RestoreAppFocus(pid));
        }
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
                output: true,
                input: false,
            }],
            output: Some(AudioDeviceState {
                id: "builtin-out".to_owned(),
                name: "MacBook Pro Speakers".to_owned(),
                volume: Some(vol),
                muted: Some(muted),
            }),
            input: None,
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
            power,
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

    fn session_snapshot(&self) -> SessionSnapshot {
        SessionSnapshot {
            locked: false,
            active: true,
        }
    }

    fn wifi_snapshot(&self) -> WifiSnapshot {
        WifiSnapshot {
            powered: true,
            ssid: Some("GaryLab".to_owned()),
            rssi: Some(-42),
        }
    }

    fn now_playing_snapshot(&self) -> NowPlayingSnapshot {
        NowPlayingSnapshot::default()
    }

    fn send_media_command(&self, cmd: MediaCommand) -> bool {
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::MediaCommand(cmd));
            return true;
        }
        false
    }

    fn power_action(&self, action: PowerAction) -> Result<(), String> {
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::PowerAction(action));
        }
        Ok(())
    }

    fn set_stay_awake(&self, mode: AwakeMode) -> Result<(), String> {
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::StayAwake(mode));
        }
        Ok(())
    }

    fn paste_into_frontmost(&self) -> Result<PasteResult, String> {
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::Paste);
        }
        Ok(PasteResult {
            app: Some("com.apple.finder".to_owned()),
            name: Some("Finder".to_owned()),
        })
    }

    fn post_notification(&self, post: &NotificationPost) -> Result<(), String> {
        if let Ok(mut g) = self.inner.lock() {
            g.mutations
                .push(FakeMutation::PostNotification(post.clone()));
        }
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
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::SeekMedia(seconds));
        }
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
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::PickColor);
        }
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
        if let Ok(mut g) = self.inner.lock() {
            g.mutations
                .push(FakeMutation::TrayPress(id.to_owned(), opts.clone()));
        }
        Ok(id == "tray-1")
    }

    fn set_hyperkey(&self, spec: Option<HyperKeySpec>) -> Result<(), String> {
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::SetHyperKey(spec));
        }
        Ok(())
    }
}
