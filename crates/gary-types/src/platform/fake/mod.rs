//! Deterministic in-memory [`Platform`] + [`PermissionsPort`] for hermetic tests.

mod desktop;
mod media;
mod mutations;
mod system;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use crate::color::Rgba;
use crate::geometry::{DisplayInfo, SurfaceLayer};
use crate::id::{DisplayId, Pid};
use crate::input::{Hotkey, HyperKeySpec};
use crate::invariant::InvariantViolation;
use crate::permissions::{Permission, PermissionState, PermissionsPort};
use crate::platform::{
    AirPlayTarget, AudioDeviceSummary, AudioScope, AudioSnapshot, AwakeMode, BatterySnapshot,
    BluetoothSnapshot, CalendarSnapshot, CameraDevice, CameraFrame, CameraResolution,
    CameraSystemEffects, DiagnosticsSnapshot, DockEdge, Equalizer, FocusSnapshot, InstalledApp,
    MediaCommand, NowPlayingSnapshot, Platform, PowerAction, RasterImage, WifiNetwork,
    WifiSnapshot,
};

pub use mutations::FakeMutation;

use desktop::DesktopState;
use media::{AudioState, ConnectivityState};
use system::{InputState, PermissionsState};

struct FakeCameraGuard {
    inner: Arc<Mutex<Inner>>,
}

impl Drop for FakeCameraGuard {
    fn drop(&mut self) {
        if let Ok(mut g) = self.inner.lock() {
            g.mutations.push(FakeMutation::StopCameraCapture);
        }
    }
}

struct Inner {
    desktop: DesktopState,
    audio: AudioState,
    connectivity: ConnectivityState,
    input: InputState,
    permissions: PermissionsState,
    awake_mode: AwakeMode,
    now_playing: NowPlayingSnapshot,
    installed_apps: Vec<InstalledApp>,
    clipboard_text: Option<String>,
    calendar: CalendarSnapshot,
    camera_devices: Vec<CameraDevice>,
    camera_effects: CameraSystemEffects,
    camera_error: Option<String>,
    mutations: Vec<FakeMutation>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            desktop: DesktopState::default(),
            audio: AudioState::default(),
            connectivity: ConnectivityState::default(),
            input: InputState::default(),
            permissions: PermissionsState::default(),
            awake_mode: AwakeMode::Off,
            now_playing: NowPlayingSnapshot::default(),
            installed_apps: Vec::new(),
            clipboard_text: None,
            calendar: CalendarSnapshot::default(),
            camera_devices: Vec::new(),
            camera_effects: CameraSystemEffects::default(),
            camera_error: None,
            mutations: Vec::new(),
        }
    }
}

pub(super) fn is_canonical_unit(value: f32) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value) && value.to_bits() != (-0.0_f32).to_bits()
}

pub(super) fn clamp_unit(value: f32) -> f32 {
    if value.is_finite() {
        let clamped = value.clamp(0.0, 1.0);
        if clamped == 0.0 { 0.0 } else { clamped }
    } else {
        0.0
    }
}

/// Hermetic in-memory fake implementing both [`Platform`] and [`PermissionsPort`].
pub struct FakePlatform {
    inner: Arc<Mutex<Inner>>,
}

impl Default for FakePlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl FakePlatform {
    /// Creates a fake platform initialized with deterministic default host state.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner::default())),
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

    /// Replaces the active display topology reported by [`Platform::snapshot_displays`].
    pub fn set_displays(&self, displays: Vec<DisplayInfo>) {
        self.mutate(|g| g.desktop.displays = displays);
    }

    /// Replaces the snapshot reported by [`Platform::now_playing_snapshot`].
    pub fn set_now_playing(&self, snapshot: NowPlayingSnapshot) {
        self.mutate(|g| g.now_playing = snapshot);
    }

    /// Replaces the installed application list reported by [`Platform::installed_apps`].
    pub fn set_installed_apps(&self, apps: Vec<InstalledApp>) {
        self.mutate(|g| g.installed_apps = apps);
    }

    /// Replaces the audio endpoint list and active output/input device ids.
    pub fn set_audio_devices(
        &self,
        devices: Vec<AudioDeviceSummary>,
        output_id: Option<String>,
        input_id: Option<String>,
    ) {
        self.mutate(|g| g.audio.set_devices(devices, output_id, input_id));
    }

    /// Replaces the result returned by [`Platform::airplay_targets`].
    pub fn set_airplay_targets(&self, targets: Result<Vec<AirPlayTarget>, String>) {
        self.mutate(|g| g.audio.set_airplay_targets(targets));
    }

    /// Forces [`Platform::set_equalizer`] to return an error (or clears the injected error).
    pub fn set_equalizer_error(&self, err: Option<String>) {
        self.mutate(|g| g.audio.set_equalizer_error(err));
    }

    /// Sets the authorization state for one permission without recording a mutation.
    pub fn set_permission(&self, perm: Permission, state: PermissionState) {
        self.mutate(|g| g.permissions.set_state(perm, state));
    }

    /// Replaces the snapshot reported by [`Platform::calendar_snapshot`].
    pub fn set_calendar_snapshot(&self, snapshot: CalendarSnapshot) {
        self.mutate(|g| g.calendar = snapshot);
    }

    /// Replaces the device list reported by [`Platform::camera_devices`].
    pub fn set_camera_devices(&self, devices: Vec<CameraDevice>) {
        self.mutate(|g| g.camera_devices = devices);
    }

    /// Replaces the simulated AVFoundation video effects state for camera tests.
    pub fn set_camera_effects(&self, effects: CameraSystemEffects) {
        self.mutate(|g| g.camera_effects = effects);
    }

    /// Forces [`Platform::start_camera_capture`] to fail with `err` (or clears the injected error).
    pub fn set_camera_error(&self, err: Option<String>) {
        self.mutate(|g| g.camera_error = err);
    }

    /// Returns the currently registered global hotkey set.
    #[must_use]
    pub fn global_hotkeys(&self) -> BTreeSet<Hotkey> {
        self.with_state(|g| g.input.global_hotkeys.clone())
            .unwrap_or_default()
    }

    /// Invokes the registered global hotkey callback if `hotkey` is currently claimed.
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
        g.input.check_invariants()?;
        g.permissions.check_invariants()?;
        drop(g);
        system::check_battery_invariants(&self.battery_snapshot())?;
        Ok(())
    }

    /// Drains and returns all host mutations recorded since the previous call.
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
            if perm == Permission::Calendars {
                g.calendar.permission = state;
            }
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
    fn installed_apps(&self) -> Vec<InstalledApp> {
        self.with_state(|g| g.installed_apps.clone())
            .unwrap_or_default()
    }
    fn reveal_in_finder(&self, path: &str) -> Result<(), String> {
        self.record(FakeMutation::RevealInFinder(path.to_owned()));
        Ok(())
    }
    fn write_clipboard_text(&self, text: &str) -> bool {
        self.mutate_record(|g| {
            g.clipboard_text = Some(text.to_owned());
            FakeMutation::WriteClipboard(text.to_owned())
        })
    }
    fn read_clipboard_text(&self) -> Option<String> {
        self.with_state(|g| g.clipboard_text.clone()).flatten()
    }
    fn diagnostics(&self) -> DiagnosticsSnapshot {
        system::diagnostics(self.with_state(|g| g.desktop.displays.len()).unwrap_or(0))
    }
    fn battery_snapshot(&self) -> BatterySnapshot {
        system::default_battery()
    }
    fn activate_app(&self, app: &str) -> Result<(), String> {
        self.record(FakeMutation::ActivateApp(app.to_owned()));
        Ok(())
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
        self.mutate_record(|g| g.audio.set_default_device(scope, device_id))
    }
    fn set_equalizer(&self, eq: Option<Equalizer>) -> Result<(), String> {
        self.mutate(|g| {
            let (res, mutation) = g.audio.set_equalizer(eq);
            g.mutations.push(mutation);
            res
        })
        .unwrap_or_else(|| Err("lock poisoned".to_owned()))
    }
    fn current_equalizer(&self) -> Option<Equalizer> {
        self.with_state(|g| g.audio.current_equalizer()).flatten()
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
    fn now_playing_snapshot(&self) -> NowPlayingSnapshot {
        self.with_state(|g| g.now_playing.clone())
            .unwrap_or_default()
    }
    fn send_media_command(&self, cmd: MediaCommand) -> bool {
        self.mutate_record(|_| FakeMutation::MediaCommand(cmd))
    }
    fn power_action(&self, action: PowerAction) -> Result<(), String> {
        self.record(FakeMutation::PowerAction(action));
        Ok(())
    }
    fn stay_awake_mode(&self) -> AwakeMode {
        self.with_state(|g| g.awake_mode).unwrap_or(AwakeMode::Off)
    }
    fn set_stay_awake(&self, mode: AwakeMode) -> Result<(), String> {
        if self.mutate_record(|g| {
            g.awake_mode = mode;
            FakeMutation::StayAwake(mode)
        }) {
            Ok(())
        } else {
            Err("lock poisoned".to_owned())
        }
    }
    fn sample_wallpaper_band(&self, _display: &DisplayId) -> Option<Rgba> {
        self.with_state(|g| g.desktop.wallpaper_band_avg)
    }
    fn set_wallpaper(&self, path: &str) -> Result<(), String> {
        if path.is_empty() {
            return Err("wallpaper path must not be empty".to_owned());
        }
        self.record(FakeMutation::SetWallpaper(path.to_owned()));
        Ok(())
    }
    fn seek_media(&self, seconds: f64) -> bool {
        self.record(FakeMutation::SeekMedia(seconds));
        seconds.is_finite() && seconds >= 0.0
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
    fn airplay_targets(&self) -> Result<Vec<AirPlayTarget>, String> {
        self.with_state(|g| g.audio.airplay_targets())
            .unwrap_or_else(media::airplay_targets)
    }
    fn select_airplay(&self, name: &str) -> Result<(), String> {
        self.mutate_record(|g| g.audio.select_airplay(name));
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
        self.record(FakeMutation::WifiRequestLocation);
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
    fn stop_plugin_resources(&self, holder: &str) {
        self.record(FakeMutation::StopPluginResources(holder.to_owned()));
    }
    fn open_url(&self, url: &str) -> Result<(), String> {
        self.record(FakeMutation::OpenUrl(url.to_owned()));
        Ok(())
    }
    fn paste_text(&self, text: &str) -> bool {
        self.mutate_record(|g| {
            g.clipboard_text = Some(text.to_owned());
            FakeMutation::PasteText(text.to_owned())
        })
    }
    fn write_clipboard_image_png(&self, _rgba: &[u8], width: u32, height: u32) -> bool {
        self.mutate_record(|_| FakeMutation::WriteClipboardImage(width, height))
    }
    fn save_image_png(
        &self,
        path: &std::path::Path,
        _rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        self.record(FakeMutation::SaveImagePng(
            path.display().to_string(),
            width,
            height,
        ));
        Ok(())
    }
    fn calendar_snapshot(&self) -> CalendarSnapshot {
        self.with_state(|g| g.calendar.clone()).unwrap_or_default()
    }
    fn camera_devices(&self) -> Vec<CameraDevice> {
        self.with_state(|g| g.camera_devices.clone())
            .unwrap_or_default()
    }
    fn camera_system_effects(&self, _device_id: Option<&str>) -> CameraSystemEffects {
        self.with_state(|g| g.camera_effects).unwrap_or_default()
    }
    fn set_camera_center_stage(&self, enabled: bool) -> bool {
        self.mutate(|g| {
            g.mutations
                .push(FakeMutation::SetCameraCenterStage(enabled));
            if g.camera_effects.center_stage_supported {
                g.camera_effects.center_stage_enabled = enabled;
                true
            } else {
                false
            }
        })
        .unwrap_or(false)
    }
    fn show_camera_video_effects(&self) -> bool {
        self.record(FakeMutation::ShowCameraVideoEffects);
        true
    }
    fn start_camera_capture(
        &self,
        device_id: Option<&str>,
        resolution: CameraResolution,
        _on_frame: Arc<dyn Fn(CameraFrame) + Send + Sync>,
        _on_error: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Box<dyn Send>, String> {
        let err = self.mutate(|g| {
            g.mutations.push(FakeMutation::StartCameraCapture(
                device_id.map(ToOwned::to_owned),
                resolution,
            ));
            g.camera_error.clone()
        });
        if let Some(Some(message)) = err {
            return Err(message);
        }
        Ok(Box::new(FakeCameraGuard {
            inner: Arc::clone(&self.inner),
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tear_pbt::prelude::*;

    use super::{FakeMutation, FakePlatform, clamp_unit, desktop};
    use crate::input::{Hotkey, KeyName, Modifiers};
    use crate::permissions::{Permission, PermissionState};
    use crate::platform::{AudioScope, AwakeMode, DockEdge, Platform};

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

    fn hostile_f64_gen() -> Gen<f64> {
        gens::one_of([
            gens::constant(f64::NAN),
            gens::constant(-f64::NAN),
            gens::constant(f64::INFINITY),
            gens::constant(f64::NEG_INFINITY),
            gens::constant(-0.0),
            gens::constant(0.0),
            gens::constant(-f64::MIN_POSITIVE),
            gens::constant(f64::MIN_POSITIVE),
            gens::constant(-1.0),
            gens::constant(1.0),
            gens::constant(f64::MIN),
            gens::constant(f64::MAX),
            gens::u64_range(0..=u64::MAX).map(f64::from_bits),
        ])
    }

    fn awake_mode_gen() -> Gen<AwakeMode> {
        gens::constant_from([AwakeMode::Off, AwakeMode::System, AwakeMode::Display])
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
        SeekMedia(f64),
        SetStayAwake(AwakeMode),
        CheckPerm(Permission),
        RequestPerm(Permission),
        OpenSettings(Option<Permission>),
        SetHotkeys(Vec<Hotkey>),
        TriggerHotkey(Hotkey),
        SetMenuBarHidden(bool),
        SetDockAutoHide(bool),
        SetDockReserve(Option<f64>),
        SetBluetoothPower(bool),
        RevealInFinder,
        WriteClipboard,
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
            hostile_f64_gen().map(Op::SeekMedia),
            awake_mode_gen().map(Op::SetStayAwake),
            perm.clone().map(Op::CheckPerm),
            perm.map(Op::RequestPerm),
            opt_perm.map(Op::OpenSettings),
            gens::vec(hotkey_gen(), 0..=4).map(Op::SetHotkeys),
            hotkey_gen().map(Op::TriggerHotkey),
            gens::bool().map(Op::SetMenuBarHidden),
            gens::bool().map(Op::SetDockAutoHide),
            dock_res.map(Op::SetDockReserve),
            gens::bool().map(Op::SetBluetoothPower),
            gens::constant(Op::RevealInFinder),
            gens::constant(Op::WriteClipboard),
        ])
    }
    #[tear_pbt::test]
    fn clamp_unit_normalizes_negative_zero_and_hostile_floats() {
        property(hostile_f32_gen(), |_cx, raw| {
            let stored = clamp_unit(raw);
            prop_assert!(stored.is_finite() && (0.0..=1.0).contains(&stored));
            prop_assert_ne!(stored.to_bits(), (-0.0_f32).to_bits());
            if !raw.is_finite() || raw <= 0.0 {
                prop_assert_eq!(stored.to_bits(), 0.0_f32.to_bits());
            } else if raw >= 1.0 {
                prop_assert_eq!(stored, 1.0);
            } else {
                prop_assert_eq!(stored, raw);
            }
        })
        .check();
    }

    #[tear_pbt::test]
    fn brightness_preserves_invariants_under_hostile_floats() {
        property(hostile_f32_gen(), |_cx, raw| {
            let fake = FakePlatform::new();
            assert!(fake.set_brightness(None, raw));
            prop_assert!(fake.check_invariants().is_ok());

            let stored = fake.get_brightness(None).expect("brightness present");
            prop_assert!(stored.is_finite() && (0.0..=1.0).contains(&stored));
            prop_assert_ne!(stored.to_bits(), (-0.0_f32).to_bits());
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
                prop_assert_ne!(stored.to_bits(), (-0.0_f32).to_bits());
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
    fn fake_raster_enforces_bounds_and_avoids_overflow() {
        let point_size_gen = gens::one_of([
            gens::constant(f64::NAN),
            gens::constant(-f64::NAN),
            gens::constant(f64::INFINITY),
            gens::constant(f64::NEG_INFINITY),
            gens::constant(-0.0),
            gens::constant(0.0),
            gens::constant(-1.0),
            gens::constant(f64::MIN),
            gens::constant(f64::MIN_POSITIVE),
            gens::constant(1e6),
            gens::constant(f64::MAX),
            gens::u16_range(1..=6400).map(|n| f64::from(n) / 100.0),
        ]);
        let scale_gen = gens::constant_from([0usize, 1, 2, 3, 4, 1_000_000, usize::MAX]);
        let max_side_gen =
            gens::constant_from([0u32, 1, 4, 32, 128, 512, 32_768, 65_536, u32::MAX]);
        let shade_gen = gens::constant_from([0u8, 200, 255]);

        property(
            gens::tuple((
                gens::bool(),
                point_size_gen,
                scale_gen,
                max_side_gen,
                shade_gen,
            )),
            |_cx, (valid, point_size, scale, max_side, shade)| {
                let res = desktop::fake_raster(valid, point_size, scale, max_side, shade);
                let inputs_valid = valid
                    && point_size.is_finite()
                    && point_size > 0.0
                    && scale > 0
                    && max_side > 0;
                if !inputs_valid {
                    prop_assert!(res.is_none());
                    return;
                }
                let expected_side = ((point_size * scale as f64).ceil() as u32).clamp(1, max_side);
                let expected_len = expected_side
                    .checked_mul(expected_side)
                    .and_then(|px| px.checked_mul(4))
                    .and_then(|bytes| usize::try_from(bytes).ok());
                match (res, expected_len) {
                    (Some(img), Some(len)) => {
                        prop_assert_eq!(img.width, expected_side);
                        prop_assert_eq!(img.height, expected_side);
                        prop_assert_eq!(img.rgba.len(), len);
                        prop_assert_eq!(
                            img.rgba.len(),
                            (img.width as usize) * (img.height as usize) * 4
                        );
                        prop_assert!(img.rgba.iter().all(|&b| b == shade));
                    }
                    (None, None) => {}
                    (other, exp) => {
                        prop_assert!(
                            false,
                            "fake_raster mismatch: got is_some={} expected is_some={}",
                            other.is_some(),
                            exp.is_some()
                        );
                    }
                }
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn seek_media_accepts_iff_finite_non_negative() {
        property(hostile_f64_gen(), |_cx, seconds| {
            let fake = FakePlatform::new();
            let accepted = fake.seek_media(seconds);
            prop_assert_eq!(accepted, seconds.is_finite() && seconds >= 0.0);

            let mutations = fake.take_mutations();
            prop_assert_eq!(mutations.len(), 1);
            match mutations.first() {
                Some(FakeMutation::SeekMedia(recorded)) => {
                    prop_assert_eq!(recorded.to_bits(), seconds.to_bits());
                }
                other => prop_assert!(false, "unexpected mutation: {other:?}"),
            }
            prop_assert!(fake.check_invariants().is_ok());
        })
        .check();
    }

    #[tear_pbt::test]
    fn stay_awake_round_trips_mode() {
        property(gens::vec(awake_mode_gen(), 1..=20), |_cx, modes| {
            let fake = FakePlatform::new();
            prop_assert_eq!(fake.stay_awake_mode(), AwakeMode::Off);
            for mode in modes {
                prop_assert!(fake.set_stay_awake(mode).is_ok());
                prop_assert_eq!(fake.stay_awake_mode(), mode);
                prop_assert_eq!(fake.take_mutations(), vec![FakeMutation::StayAwake(mode)]);
                prop_assert!(fake.check_invariants().is_ok());
            }
        })
        .check();
    }

    #[tear_pbt::test]
    fn operation_sequences_preserve_invariants() {
        property(gens::vec(op_gen(), 1..=40), |_cx, ops| {
            let fake = FakePlatform::new();
            let hits = Arc::new(AtomicUsize::new(0));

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
                    Op::SeekMedia(secs) => {
                        prop_assert_eq!(fake.seek_media(secs), secs.is_finite() && secs >= 0.0);
                    }
                    Op::SetStayAwake(mode) => {
                        prop_assert!(fake.set_stay_awake(mode).is_ok());
                        prop_assert_eq!(fake.stay_awake_mode(), mode);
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
                    Op::RevealInFinder => {
                        prop_assert!(fake.reveal_in_finder("/Applications/Safari.app").is_ok());
                    }
                    Op::WriteClipboard => {
                        prop_assert!(fake.write_clipboard_text("gary"));
                    }
                }
                prop_assert!(fake.check_invariants().is_ok());
            }
        })
        .check();
    }
}
