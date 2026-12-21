//! Deterministic in-memory [`Platform`] + [`PermissionsPort`] for hermetic tests.

mod desktop;
mod media;
mod mutations;
mod system;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::color::Rgba;
use crate::geometry::{DisplayInfo, SurfaceLayer};
use crate::id::{DisplayId, Pid};
use crate::input::{Hotkey, HyperKeySpec};
use crate::invariant::InvariantViolation;
use crate::permissions::{Permission, PermissionState, PermissionsPort};
use crate::platform::{
    AirPlayTarget, AppInfo, AppsSnapshot, AudioScope, AudioSnapshot, AwakeMode, BarcodeResult,
    BatterySnapshot, BluetoothSnapshot, CalendarEvent, CalendarInfo, CalendarSnapshot,
    ClipboardSnapshot, DiagnosticsSnapshot, DockEdge, Equalizer, FocusSnapshot, InstalledApp,
    MediaCommand, NotificationPost, PasteResult, Platform, PowerAction, RasterImage, ScreenArea,
    ScreenCaptureOptions, ScreenRecordOptions, SystemSnapshot, TrayPressOptions, TraySnapshot,
    WallpaperInfo, WifiNetwork, WifiSnapshot,
};

pub use mutations::FakeMutation;

use desktop::DesktopState;
use media::{AudioState, ConnectivityState};
use system::{ClipboardState, InputState, PermissionsState};

struct Inner {
    desktop: DesktopState,
    audio: AudioState,
    connectivity: ConnectivityState,
    clipboard: ClipboardState,
    input: InputState,
    permissions: PermissionsState,
    battery: BatterySnapshot,
    mutations: Vec<FakeMutation>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            desktop: DesktopState::default(),
            audio: AudioState::default(),
            connectivity: ConnectivityState::default(),
            clipboard: ClipboardState::default(),
            input: InputState::default(),
            permissions: PermissionsState::default(),
            battery: system::default_battery(),
            mutations: Vec::new(),
        }
    }
}

pub(super) fn clamp_unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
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
        Self {
            inner: Mutex::new(Inner::default()),
        }
    }

    fn with_state<T>(&self, f: impl FnOnce(&Inner) -> T) -> Option<T> {
        self.inner.lock().ok().map(|g| f(&g))
    }

    fn mutate<T>(&self, f: impl FnOnce(&mut Inner) -> T) -> Option<T> {
        self.inner.lock().ok().map(|mut g| f(&mut g))
    }

    fn mutate_record(&self, f: impl FnOnce(&mut Inner) -> FakeMutation) -> bool {
        self.mutate(|g| {
            let m = f(g);
            g.mutations.push(m);
        })
        .is_some()
    }

    fn record(&self, mutation: FakeMutation) {
        self.mutate(|g| g.mutations.push(mutation));
    }

    pub fn set_displays(&self, displays: Vec<DisplayInfo>) {
        self.mutate(|g| g.desktop.displays = displays);
    }

    #[must_use]
    pub fn global_hotkeys(&self) -> BTreeSet<Hotkey> {
        self.with_state(|g| g.input.global_hotkeys.clone())
            .unwrap_or_default()
    }

    pub fn trigger_global_hotkey(&self, hotkey: Hotkey) -> bool {
        let cb = self.with_state(|g| g.input.callback_for(&hotkey)).flatten();
        match cb {
            Some(cb) => {
                cb(hotkey);
                true
            }
            None => false,
        }
    }

    /// Verifies mutable fake state stays within the value ranges the platform promises.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let g = self
            .inner
            .lock()
            .map_err(|_| InvariantViolation::new("FakePlatform", "state lock poisoned"))?;
        g.desktop.check_invariants()?;
        g.audio.check_invariants()?;
        g.clipboard.check_invariants()?;
        g.permissions.check_invariants()?;
        Ok(())
    }

    #[must_use]
    pub fn take_mutations(&self) -> Vec<FakeMutation> {
        self.mutate(|g| std::mem::take(&mut g.mutations))
            .unwrap_or_default()
    }
}

impl PermissionsPort for FakePlatform {
    fn check(&self, perm: Permission) -> PermissionState {
        self.with_state(|g| g.permissions.check(perm))
            .unwrap_or(PermissionState::NotDetermined)
    }

    fn request(&self, perm: Permission) -> PermissionState {
        self.mutate(|g| {
            let (state, m) = g.permissions.request(perm);
            g.mutations.push(m);
            state
        })
        .unwrap_or(PermissionState::Unavailable)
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
        desktop::window_level(layer)
    }
    fn snapshot_displays(&self) -> Vec<DisplayInfo> {
        self.with_state(|g| g.desktop.displays.clone())
            .unwrap_or_default()
    }
    fn read_clipboard_text(&self) -> Option<String> {
        self.with_state(|g| g.clipboard.text.clone()).flatten()
    }
    fn write_clipboard_text(&self, text: &str) -> bool {
        self.mutate_record(|g| g.clipboard.write_text(text))
    }
    fn clipboard_snapshot(&self) -> ClipboardSnapshot {
        self.with_state(|g| g.clipboard.snapshot())
            .unwrap_or_default()
    }
    fn get_brightness(&self, _display: Option<&DisplayId>) -> Option<f32> {
        self.with_state(|g| g.desktop.brightness)
    }
    fn set_brightness(&self, display: Option<&DisplayId>, level: f32) -> bool {
        self.mutate_record(|g| g.desktop.set_brightness(display, level))
    }
    fn set_menubar_hidden(&self, hidden: bool) -> bool {
        self.mutate_record(|_| FakeMutation::SetMenuBarHidden(hidden))
    }
    fn get_dock_autohide(&self) -> Option<bool> {
        self.with_state(|g| g.desktop.dock_autohide)
    }
    fn set_dock_autohide(&self, enabled: bool) -> bool {
        self.mutate_record(|g| g.desktop.set_dock_autohide(enabled))
    }
    fn set_dock_reserve(&self, reserve: Option<(DockEdge, f64)>) -> bool {
        self.mutate_record(|_| FakeMutation::SetDockReserve(reserve))
    }
    fn rasterize_symbol(&self, name: &str, point_size: f64, scale: usize) -> Option<RasterImage> {
        desktop::fake_raster(!name.is_empty(), point_size, scale, 128, 255)
    }
    fn rasterize_app_icon(
        &self,
        app_path: &Path,
        point_size: f64,
        scale: usize,
    ) -> Option<RasterImage> {
        desktop::fake_raster(
            !app_path.as_os_str().is_empty(),
            point_size,
            scale,
            512,
            200,
        )
    }
    fn system_snapshot(&self) -> SystemSnapshot {
        system::system_snapshot()
    }
    fn diagnostics(&self) -> DiagnosticsSnapshot {
        system::diagnostics(self.with_state(|g| g.desktop.displays.len()).unwrap_or(0))
    }
    fn battery_snapshot(&self) -> BatterySnapshot {
        self.with_state(|g| g.battery.clone()).unwrap_or_default()
    }
    fn apps_snapshot(&self) -> AppsSnapshot {
        system::apps_snapshot()
    }
    fn installed_apps(&self) -> Vec<InstalledApp> {
        system::installed_apps()
    }
    fn launch_app(&self, app: &str) -> Result<AppInfo, String> {
        self.record(FakeMutation::LaunchApp(app.to_owned()));
        Ok(system::fake_app(app))
    }
    fn activate_app(&self, app: &str) -> Result<AppInfo, String> {
        self.record(FakeMutation::ActivateApp(app.to_owned()));
        Ok(system::fake_app(app))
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
        self.with_state(|g| g.audio.snapshot())
            .unwrap_or_else(|| AudioState::default().snapshot())
    }
    fn set_audio_volume(&self, scope: AudioScope, volume: f32) -> bool {
        self.mutate_record(|g| g.audio.set_volume(scope, volume))
    }
    fn set_audio_muted(&self, scope: AudioScope, muted: bool) -> bool {
        self.mutate_record(|g| g.audio.set_muted(scope, muted))
    }
    fn set_default_audio_device(&self, scope: AudioScope, device_id: &str) -> bool {
        self.mutate_record(|_| FakeMutation::SetDefaultAudioDevice(scope, device_id.to_owned()))
    }
    fn bluetooth_snapshot(&self) -> BluetoothSnapshot {
        self.with_state(|g| g.connectivity.bluetooth_snapshot())
            .unwrap_or_else(|| media::bluetooth_snapshot_for(None))
    }
    fn set_bluetooth_power(&self, enabled: bool) -> bool {
        self.mutate_record(|g| g.connectivity.set_bluetooth_power(enabled))
    }
    fn focus_snapshot(&self) -> FocusSnapshot {
        system::focus_snapshot()
    }
    fn wifi_snapshot(&self) -> WifiSnapshot {
        media::wifi_snapshot()
    }
    fn send_media_command(&self, cmd: MediaCommand) -> bool {
        self.mutate_record(|_| FakeMutation::MediaCommand(cmd))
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
        Ok(system::paste_result())
    }
    fn post_notification(&self, post: &NotificationPost) -> Result<(), String> {
        self.record(FakeMutation::PostNotification(post.clone()));
        Ok(())
    }
    fn get_wallpapers(&self) -> Vec<WallpaperInfo> {
        self.with_state(|g| g.desktop.wallpapers())
            .unwrap_or_else(|| DesktopState::default().wallpapers())
    }
    fn set_wallpaper(&self, path: &str, display: Option<&DisplayId>) -> Result<(), String> {
        let _ = self.mutate_record(|g| g.desktop.set_wallpaper(path, display));
        Ok(())
    }
    fn sample_wallpaper_band(&self, _display: &DisplayId) -> Option<Rgba> {
        self.with_state(|g| g.desktop.wallpaper_band_avg)
    }
    fn vision_read_text(&self, image_path: &str) -> Result<String, String> {
        media::vision_read_text(image_path)
    }
    fn vision_read_codes(&self, image_path: &str) -> Result<Vec<BarcodeResult>, String> {
        media::vision_read_codes(image_path)
    }
    fn seek_media(&self, seconds: f64) -> bool {
        self.record(FakeMutation::SeekMedia(seconds));
        seconds.is_finite() && seconds >= 0.0
    }
    fn calendar_snapshot(&self) -> CalendarSnapshot {
        system::calendar_snapshot()
    }
    fn calendar_list(&self) -> Result<Vec<CalendarInfo>, String> {
        system::calendar_list()
    }
    fn calendar_events(&self, start_ms: i64, end_ms: i64) -> Result<Vec<CalendarEvent>, String> {
        system::calendar_events(start_ms, end_ms)
    }
    fn pick_color(&self) -> Result<Option<String>, String> {
        self.record(FakeMutation::PickColor);
        Ok(Some("#3b82f6".to_owned()))
    }
    fn tray_snapshot(&self) -> TraySnapshot {
        desktop::tray_snapshot()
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
        if self.mutate_record(|g| g.input.set_global_hotkeys(hotkeys, on_press)) {
            Ok(())
        } else {
            Err("lock poisoned".to_owned())
        }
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
        media::airplay_targets()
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
        media::wifi_scan()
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
        desktop::screen_select()
    }
    fn screen_capture(
        &self,
        area: ScreenArea,
        opts: ScreenCaptureOptions,
    ) -> Result<String, String> {
        let (out, m) = desktop::prepare_capture(area, opts)?;
        self.record(m);
        Ok(out)
    }
    fn screen_record(
        &self,
        holder: &str,
        area: ScreenArea,
        path: String,
        opts: ScreenRecordOptions,
    ) -> Result<String, String> {
        let (out, m) = desktop::prepare_record(holder, area, path, opts)?;
        self.record(m);
        Ok(out)
    }
    fn screen_stop_recording(&self, holder: &str) -> Result<Option<String>, String> {
        self.record(FakeMutation::ScreenStopRecording(holder.to_owned()));
        Ok(Some("/tmp/fake-recording.mov".to_owned()))
    }
    fn stop_plugin_resources(&self, holder: &str) {
        self.record(FakeMutation::StopPluginResources(holder.to_owned()));
    }
    fn write_clipboard_image(&self, path: &Path) -> Result<isize, String> {
        self.mutate(|g| {
            let (c, m) = g.clipboard.write_image(path);
            g.mutations.push(m);
            c
        })
        .ok_or_else(|| "lock poisoned".to_owned())
    }
    fn write_clipboard_files(&self, paths: &[PathBuf]) -> Result<isize, String> {
        self.mutate(|g| {
            let (c, m) = g.clipboard.write_files(paths);
            g.mutations.push(m);
            c
        })
        .ok_or_else(|| "lock poisoned".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tear_pbt::prelude::*;

    use super::{FakeMutation, FakePlatform, clamp_unit};
    use crate::input::{Hotkey, KeyName, Modifiers};
    use crate::permissions::{Permission, PermissionState};
    use crate::platform::{AudioScope, DockEdge, Platform};

    fn hostile_f32_gen() -> Gen<f32> {
        gens::one_of([
            gens::constant(f32::NAN),
            gens::constant(-f32::NAN),
            gens::constant(f32::INFINITY),
            gens::constant(f32::NEG_INFINITY),
            gens::constant(-0.0),
            gens::constant(0.0),
            gens::constant(1.0),
            gens::constant(-1.0),
            gens::constant(-100.0),
            gens::constant(100.0),
            gens::constant(f32::MIN),
            gens::constant(f32::MAX),
            gens::constant(f32::EPSILON),
            gens::u32_range(0..=u32::MAX).map(f32::from_bits),
        ])
    }

    fn hotkey_gen() -> Gen<Hotkey> {
        let keys = gens::constant_from(["a", "z", "0", "space", "return", "f1", "f12"]);
        gens::tuple((gens::u8_range(1..=15), keys)).map(|(bits, raw)| {
            let mut mods = Modifiers::NONE;
            if bits & 1 != 0 {
                mods = mods.union(Modifiers::CMD);
            }
            if bits & 2 != 0 {
                mods = mods.union(Modifiers::CTRL);
            }
            if bits & 4 != 0 {
                mods = mods.union(Modifiers::ALT);
            }
            if bits & 8 != 0 {
                mods = mods.union(Modifiers::SHIFT);
            }
            let key = KeyName::parse(raw).expect("valid key");
            Hotkey::new(mods, key).expect("non-empty modifiers")
        })
    }

    #[derive(Debug, Clone)]
    enum Op {
        SetBrightness(f32),
        SetVolume(AudioScope, f32),
        SetMuted(AudioScope, bool),
        WriteClipboardText(String),
        WriteClipboardImage(String),
        WriteClipboardFiles(Vec<String>),
        CheckPerm(Permission),
        RequestPerm(Permission),
        OpenSettings(Option<Permission>),
        SetHotkeys(Vec<Hotkey>),
        TriggerHotkey(Hotkey),
        SetMenuBarHidden(bool),
        SetDockAutoHide(bool),
        SetDockReserve(Option<f64>),
        SetBluetoothPower(bool),
    }

    fn op_gen() -> Gen<Op> {
        let scope = gens::constant_from([AudioScope::Output, AudioScope::Input]);
        let perm = gens::constant_from(Permission::ALL);
        let opt_perm = gens::one_of([gens::constant(None), perm.clone().map(Some)]);
        let dock_res = gens::one_of([
            gens::constant(None),
            gens::f64().allow_nan(true).allow_infinity(true).map(Some),
        ]);
        gens::one_of([
            hostile_f32_gen().map(Op::SetBrightness),
            gens::tuple((scope.clone(), hostile_f32_gen())).map(|(s, v)| Op::SetVolume(s, v)),
            gens::tuple((scope, gens::bool())).map(|(s, m)| Op::SetMuted(s, m)),
            gens::string().max_len(24).map(Op::WriteClipboardText),
            gens::string().max_len(24).map(Op::WriteClipboardImage),
            gens::vec(gens::string().max_len(12), 0..=4).map(Op::WriteClipboardFiles),
            perm.clone().map(Op::CheckPerm),
            perm.map(Op::RequestPerm),
            opt_perm.map(Op::OpenSettings),
            gens::vec(hotkey_gen(), 0..=4).map(Op::SetHotkeys),
            hotkey_gen().map(Op::TriggerHotkey),
            gens::bool().map(Op::SetMenuBarHidden),
            gens::bool().map(Op::SetDockAutoHide),
            dock_res.map(Op::SetDockReserve),
            gens::bool().map(Op::SetBluetoothPower),
        ])
    }

    #[test]
    fn clamp_unit_normalizes_non_finite_and_out_of_range_values() {
        let fake = FakePlatform::new();
        for (raw, expected) in [
            (f32::NAN, 0.0),
            (-f32::NAN, 0.0),
            (f32::INFINITY, 0.0),
            (f32::NEG_INFINITY, 0.0),
            (-0.5, 0.0),
            (1.5, 1.0),
            (0.42, 0.42),
        ] {
            assert!(fake.set_brightness(None, raw));
            assert!(fake.set_audio_volume(AudioScope::Output, raw));
            assert!(fake.set_audio_volume(AudioScope::Input, raw));
            let snap = fake.audio_snapshot();
            assert_eq!(fake.get_brightness(None), Some(expected));
            assert_eq!(snap.output.and_then(|o| o.volume), Some(expected));
            assert_eq!(snap.input.and_then(|i| i.volume), Some(expected));
            assert!(fake.check_invariants().is_ok());
        }
    }

    #[tear_pbt::test]
    fn brightness_preserves_invariants_under_hostile_floats() {
        property(hostile_f32_gen(), |_cx, raw| {
            let fake = FakePlatform::new();
            assert!(fake.set_brightness(None, raw));
            prop_assert!(fake.check_invariants().is_ok());

            let stored = fake.get_brightness(None).expect("brightness present");
            prop_assert!(stored.is_finite() && (0.0..=1.0).contains(&stored));
            prop_assert_eq!(stored, clamp_unit(raw));
            if !raw.is_finite() {
                prop_assert_eq!(stored, 0.0);
            }

            let mutations = fake.take_mutations();
            prop_assert_eq!(mutations, vec![FakeMutation::SetBrightness(None, stored)]);
        })
        .check();
    }

    #[tear_pbt::test]
    fn audio_volume_preserves_invariants_under_hostile_floats() {
        let scope = gens::constant_from([AudioScope::Output, AudioScope::Input]);
        property(
            gens::tuple((scope, hostile_f32_gen())),
            |_cx, (scope, raw)| {
                let fake = FakePlatform::new();
                let before = fake.audio_snapshot();
                assert!(fake.set_audio_volume(scope, raw));
                prop_assert!(fake.check_invariants().is_ok());

                let after = fake.audio_snapshot();
                let (stored, other_before, other_after) = match scope {
                    AudioScope::Output => (
                        after.output.and_then(|o| o.volume),
                        before.input.and_then(|i| i.volume),
                        after.input.and_then(|i| i.volume),
                    ),
                    AudioScope::Input => (
                        after.input.and_then(|i| i.volume),
                        before.output.and_then(|o| o.volume),
                        after.output.and_then(|o| o.volume),
                    ),
                };
                let stored = stored.expect("scoped volume present");
                prop_assert!(stored.is_finite() && (0.0..=1.0).contains(&stored));
                prop_assert_eq!(stored, clamp_unit(raw));
                if !raw.is_finite() {
                    prop_assert_eq!(stored, 0.0);
                }
                prop_assert_eq!(other_after, other_before);

                let mutations = fake.take_mutations();
                prop_assert_eq!(mutations, vec![FakeMutation::SetAudioVolume(scope, stored)]);
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn operation_sequences_preserve_invariants() {
        property(gens::vec(op_gen(), 1..=40), |_cx, ops| {
            let fake = FakePlatform::new();
            let hits = Arc::new(AtomicUsize::new(0));
            let mut expected_clip_count: isize = 0;

            for op in ops {
                match op {
                    Op::SetBrightness(v) => {
                        let _ = fake.set_brightness(None, v);
                    }
                    Op::SetVolume(scope, v) => {
                        let _ = fake.set_audio_volume(scope, v);
                    }
                    Op::SetMuted(scope, muted) => {
                        let before = fake.audio_snapshot();
                        prop_assert!(fake.set_audio_muted(scope, muted));
                        let after = fake.audio_snapshot();
                        match scope {
                            AudioScope::Output => {
                                prop_assert_eq!(after.output.and_then(|o| o.muted), Some(muted));
                                prop_assert_eq!(
                                    after.input.and_then(|i| i.muted),
                                    before.input.and_then(|i| i.muted)
                                );
                            }
                            AudioScope::Input => {
                                prop_assert_eq!(after.input.and_then(|i| i.muted), Some(muted));
                                prop_assert_eq!(
                                    after.output.and_then(|o| o.muted),
                                    before.output.and_then(|o| o.muted)
                                );
                            }
                        }
                    }
                    Op::WriteClipboardText(text) => {
                        prop_assert!(fake.write_clipboard_text(&text));
                        expected_clip_count = expected_clip_count.saturating_add(1);
                        prop_assert_eq!(fake.clipboard_snapshot().count, expected_clip_count);
                    }
                    Op::WriteClipboardImage(path) => {
                        let count = fake
                            .write_clipboard_image(Path::new(&path))
                            .expect("image write ok");
                        expected_clip_count = expected_clip_count.saturating_add(1);
                        prop_assert_eq!(count, expected_clip_count);
                    }
                    Op::WriteClipboardFiles(paths) => {
                        let bufs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
                        let count = fake.write_clipboard_files(&bufs).expect("files write ok");
                        expected_clip_count = expected_clip_count.saturating_add(1);
                        prop_assert_eq!(count, expected_clip_count);
                    }
                    Op::CheckPerm(perm) => {
                        let _ = fake.permissions().check(perm);
                    }
                    Op::RequestPerm(perm) => {
                        prop_assert_eq!(fake.permissions().request(perm), PermissionState::Granted);
                        prop_assert_eq!(fake.permissions().check(perm), PermissionState::Granted);
                    }
                    Op::OpenSettings(perm) => {
                        prop_assert!(fake.permissions().open_settings(perm));
                    }
                    Op::SetHotkeys(list) => {
                        let set: BTreeSet<Hotkey> = list.into_iter().collect();
                        let counter = Arc::clone(&hits);
                        let cb = Arc::new(move |_hk| {
                            counter.fetch_add(1, Ordering::Relaxed);
                        });
                        fake.set_global_hotkeys(set.clone(), Some(cb))
                            .expect("hotkeys ok");
                        prop_assert_eq!(fake.global_hotkeys(), set);
                    }
                    Op::TriggerHotkey(hk) => {
                        let registered = fake.global_hotkeys().contains(&hk);
                        let before = hits.load(Ordering::Relaxed);
                        let fired = fake.trigger_global_hotkey(hk);
                        prop_assert_eq!(fired, registered);
                        let after = hits.load(Ordering::Relaxed);
                        prop_assert_eq!(after, before + usize::from(registered));
                    }
                    Op::SetMenuBarHidden(h) => {
                        let _ = fake.set_menubar_hidden(h);
                    }
                    Op::SetDockAutoHide(e) => {
                        let _ = fake.set_dock_autohide(e);
                    }
                    Op::SetDockReserve(r) => {
                        let _ = fake.set_dock_reserve(r.map(|px| (DockEdge::Bottom, px)));
                    }
                    Op::SetBluetoothPower(on) => {
                        let _ = fake.set_bluetooth_power(on);
                    }
                }
                prop_assert!(fake.check_invariants().is_ok());
            }
        })
        .check();
    }
}
