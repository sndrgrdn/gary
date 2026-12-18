# Ports, Single macOS Mapper, and Dedicated Permissions Layer

## 1. Single macOS 27.3 Translation Layer (`Platform`)

All OS interactions cross a single pure-Rust trait defined in `crates/gary-types/src/platform/`
(`mod.rs`, `dto.rs`, `fake.rs`):

- `Platform` owns display enumeration, window Z-level mapping, clipboard, brightness, menu bar hide,
  Dock auto-hide / SkyLight rect reservation, SF Symbol rasterization, read-only system/battery/audio/
  apps/focus/session/wifi/now-playing telemetry, app launch/activate/quit/focus restore, CoreAudio
  volume/mute/device routing, Bluetooth power, IOKit sleep & stay-awake assertions, Cmd+V paste,
  notifications, wallpapers & 48x6 top-band luminance sampling, Vision OCR & barcode detection,
  diagnostics, and access to `&dyn PermissionsPort`.
- **Sole macOS implementation:** `crates/gary-macos` (`MacosPlatform`, `aarch64-apple-darwin` only,
  cached `OnceLock<SpiTable>`).
- **Compile-time enforcement:** Neither `gary-core`, `gary-script`, `gary-caps`, nor `gary-shell`
  depends on `gary-macos`. Only `crates/gary` instantiates `MacosPlatform` and injects
  `Arc<dyn Platform>` downward. When Apple changes a macOS API or SPI, only `crates/gary-macos`
  changes.
- **Hermetic testing:** Every crate above `gary-macos` injects `gary_types::platform::fake::FakePlatform`
  and runs the exact production code paths without touching the host Mac.

## 2. Dedicated Flat Permissions Layer (`PermissionsPort`)

Defined in `crates/gary-types/src/permissions.rs` and implemented once in
`crates/gary-macos/src/permissions.rs`:

- Completely decoupled from plugin manifests, capability catalogs, and `gary-core`.
- Uses native macOS check/prompt APIs (`AXIsProcessTrustedWithOptions`,
  `CGPreflightScreenCaptureAccess` / `CGRequestScreenCaptureAccess`, `TCCAccessPreflight`) with
  System Settings deep-link fallback.
- Exposes `check(perm)`, `check_all()`, `request(perm)`, `request_all()`, and `open_settings(perm?)`
  over Gary's flat set of 9 app-level macOS permissions (`Permission::ALL`).
- Plugins can still query or request individual permissions or everything via `@gary/permissions`,
  and users can grant everything upfront via `gary permissions grant`.