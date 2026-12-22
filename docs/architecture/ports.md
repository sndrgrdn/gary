# Ports and Permissions

This reference defines the boundary contracts for `Platform` and `PermissionsPort`. For exact method signatures and DTO types, read `crates/gary-types/src/platform/mod.rs` and `crates/gary-types/src/permissions.rs`.

Only `crates/gary-macos` implements these traits against macOS 27.3 Apple Silicon APIs. Every crate above `gary-macos` receives `Arc<dyn Platform>` from a composition root (`gary` or `garyd`).

## `Platform` boundary

`Platform` is the single translation trait between Gary's pure-Rust crates and macOS. It covers these responsibility groups:

- Permissions access via `PermissionsPort`.
- Displays, window Z-levels, brightness, System Menu Bar visibility, and Dock auto-hide and edge reservation.
- Symbol and application icon rasterization, wallpaper sampling and switching, display wallpaper sync, thumbnail caching, and memory trimming.
- Installed applications, activation, Finder reveal, focus restoration, plain-text and PNG image clipboard, URL opening, text paste, local UTC offset, diagnostics, battery, and Focus snapshots.
- Calendar snapshots via EventKit, and camera device discovery, throttled RGBA8 capture, Center Stage, and native Video Effects via AVFoundation.
- Audio volume, mute, default devices, system equalizer DSP, AirPlay targets, now-playing metadata, playback controls, and seeking.
- Hyper Key taps, global Hotkey interception, Media Key claims, power actions, Stay Awake assertions, push capability wakes, Panel open state, and directory watching.
- Wi-Fi power, scanning, joining, forgetting, and Location requests.
- Bluetooth power, device control, pairing, ref-counted discovery, access requests, and Plugin resource cleanup.

## `PermissionsPort` boundary

`PermissionsPort` isolates macOS privacy grants from Plugin manifests and `gary-core`. It checks, requests, and opens System Settings for the app-level grants enumerated in `Permission::ALL` (`Accessibility`, `AudioCapture`, `Automation`, `Bluetooth`, `Calendars`, `Camera`, and `Location`).

## Testing boundary

Behind `test-support` and in unit tests, `gary_types::platform::fake::FakePlatform` replaces `MacosPlatform` with no host side effects. Every mutation applied to `FakePlatform` is recorded as a `FakeMutation` value for Tear assertions.
