# Ports and Permissions

This reference lists the exact traits and methods in `crates/gary-types/src/platform/mod.rs` (`Platform`) and `crates/gary-types/src/permissions.rs` (`PermissionsPort`).

Only `crates/gary-macos` implements these traits against macOS 27.3 Apple Silicon APIs. Every crate above `gary-macos` accepts `Arc<dyn Platform>` and uses `gary_types::platform::fake::FakePlatform` in tests.

## `Platform` trait

`Platform` defines these methods grouped by responsibility:

### Permissions, Displays, and windowing

- `permissions(&self) -> &dyn PermissionsPort`
- `window_level(&self, layer: SurfaceLayer) -> isize`
- `snapshot_displays(&self) -> Vec<DisplayInfo>`
- `get_brightness(&self, display: Option<&DisplayId>) -> Option<f32>`
- `set_brightness(&self, display: Option<&DisplayId>, level: f32) -> bool`
- `brightness_snapshot(&self) -> BrightnessSnapshot`
- `set_menubar_hidden(&self, hidden: bool) -> bool`
- `get_dock_autohide(&self) -> Option<bool>`
- `set_dock_autohide(&self, enabled: bool) -> bool`
- `set_dock_reserve(&self, reserve: Option<(DockEdge, f64)>) -> bool`

### Graphics, wallpapers, and memory

- `rasterize_symbol(&self, name: &str, point_size: f64, scale: usize) -> Option<RasterImage>`
- `rasterize_app_icon(&self, app_path: &str, point_size: f64, scale: usize) -> Option<RasterImage>`
- `sample_wallpaper_band(&self, display: &DisplayId) -> Option<Rgba>`
- `set_wallpaper(&self, path: &str) -> Result<(), String>`
- `sync_wallpaper_displays(&self)`
- `cached_thumbnail_path(&self, src: &Path, max_side_px: u32, jpeg_quality: Option<f32>) -> Option<PathBuf>`
- `trim_memory(&self)`

### Applications, clipboard, clock, and diagnostics

- `installed_apps(&self) -> Vec<InstalledApp>`
- `activate_app(&self, app: &str) -> Result<(), String>`
- `reveal_in_finder(&self, path: &str) -> Result<(), String>`
- `restore_app_focus(&self, pid: Pid) -> bool`
- `write_clipboard_text(&self, text: &str) -> bool`
- `read_clipboard_text(&self) -> Option<String>`
- `local_utc_offset_secs(&self) -> i32`
- `diagnostics(&self) -> DiagnosticsSnapshot`
- `battery_snapshot(&self) -> BatterySnapshot`
- `focus_snapshot(&self) -> FocusSnapshot`

### Audio and media

- `audio_snapshot(&self) -> AudioSnapshot`
- `set_audio_volume(&self, scope: AudioScope, volume: f32) -> bool`
- `set_audio_muted(&self, scope: AudioScope, muted: bool) -> bool`
- `set_default_audio_device(&self, scope: AudioScope, device_id: &str) -> bool`
- `airplay_targets(&self) -> Result<Vec<AirPlayTarget>, String>`
- `select_airplay(&self, name: &str) -> Result<(), String>`
- `now_playing_snapshot(&self) -> NowPlayingSnapshot`
- `send_media_command(&self, cmd: MediaCommand) -> bool`
- `seek_media(&self, seconds: f64) -> bool`

### Input, power, and push scheduling

- `set_hyperkey(&self, spec: Option<HyperKeySpec>) -> Result<(), String>`
- `set_global_hotkeys(&self, hotkeys: BTreeSet<Hotkey>, on_press: Option<Arc<dyn Fn(Hotkey) + Send + Sync>>) -> Result<(), String>`
- `set_media_key_claims(&self, keys: BTreeSet<MediaKey>, on_event: Option<Arc<dyn Fn(MediaKeyEvent) + Send + Sync>>) -> Result<(), String>`
- `power_action(&self, action: PowerAction) -> Result<(), String>`
- `stay_awake_mode(&self) -> AwakeMode`
- `set_stay_awake(&self, mode: AwakeMode) -> Result<(), String>`
- `push_capabilities(&self) -> u32`
- `set_feed_wake(&self, wake: Option<Arc<dyn Fn(CapabilityName) + Send + Sync>>)`
- `set_panel_open(&self, cap: CapabilityName, open: bool)`
- `watch_directory(&self, dir: &Path, on_change: Arc<dyn Fn() + Send + Sync>) -> Option<Box<dyn Send>>`

### Wi-Fi, Bluetooth, and cleanup

- `wifi_snapshot(&self) -> WifiSnapshot`
- `wifi_set_power(&self, enabled: bool) -> Result<(), String>`
- `wifi_scan(&self) -> Result<Vec<WifiNetwork>, String>`
- `wifi_join(&self, ssid: &str, password: Option<&str>) -> Result<String, String>`
- `wifi_forget(&self, ssid: &str) -> Result<String, String>`
- `wifi_request_location(&self) -> Result<String, String>`
- `bluetooth_snapshot(&self) -> BluetoothSnapshot`
- `set_bluetooth_power(&self, enabled: bool) -> bool`
- `bluetooth_connect(&self, address: &str) -> Result<String, String>`
- `bluetooth_disconnect(&self, address: &str) -> Result<String, String>`
- `bluetooth_pair(&self, address: &str) -> Result<String, String>`
- `bluetooth_discover(&self, holder: &str, on: bool) -> Result<(), String>`
- `bluetooth_request_access(&self) -> Result<String, String>`
- `stop_plugin_resources(&self, holder: &str)`

## `PermissionsPort` trait

`PermissionsPort` manages four flat app-level macOS Permissions in `Permission::ALL`:

- `Permission::Accessibility` (`"accessibility"`)
- `Permission::Automation` (`"automation"`)
- `Permission::Bluetooth` (`"bluetooth"`)
- `Permission::Location` (`"location"`)

It exposes five methods:

- `check(&self, perm: Permission) -> PermissionState`
- `check_all(&self) -> PermissionReport`
- `request(&self, perm: Permission) -> PermissionState`
- `request_all(&self) -> PermissionReport`
- `open_settings(&self, perm: Option<Permission>) -> bool`
