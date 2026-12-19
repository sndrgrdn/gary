# Ports, Single macOS Mapper, and Dedicated Permissions Layer

## 1. Single macOS 27.3 Translation Layer (`Platform`)

All OS interactions cross a single pure-Rust trait defined in `crates/gary-types/src/platform/`
(`mod.rs`, `dto.rs`, `fake.rs`, `fake_mutations.rs`). `fake_mutations.rs` records every host
mutation performed on `FakePlatform` as a `FakeMutation` for test assertions. Typed state-hub
payloads live in `crates/gary-types/src/topic_payload.rs`: `TopicPayload` covers every built-in
topic plus `Json` for plugin-published `Topic::Plugin` values, with a fixed wire serialization
tested against the platform snapshots.

`Platform` owns:

- Displays, window Z-level mapping, SF Symbol rasterization, wallpapers read/set per display, and
  48x6 top-band luminance sampling.
- Structured clipboard access: `read_clipboard_text`/`write_clipboard_text` (including concealed
  writes), `read_clipboard` (`ClipboardContents`: text, saved image path, file paths),
  `write_clipboard_image` (PNG + TIFF), `write_clipboard_files`, and `clipboard_snapshot` change
  counter metadata.
- Per-display brightness get/set/snapshot.
- Menu bar hide/show, Dock autohide get/set, typed `DockEdge` dock reserve, and dock snapshot.
- Apps telemetry (running/installed/frontmost), launch/activate/quit, focus restore, system,
  battery, focus, session, Wi-Fi, now-playing, calendar, and tray snapshots; diagnostics and local
  UTC offset.
- Audio: output/input volume, mute, default device selection, snapshot, per-app output volume via
  process audio tap, system parametric equalizer, AirPlay target list/select, now-playing media
  commands and seek.
- Connectivity mutations: Bluetooth power toggle, connect/disconnect/pair, ref-counted discover,
  access request; Wi-Fi power, scan, join, forget, and Location request.
- Interaction services: calendar calendars/events queries, Color Picker `pick_color`, Tray snapshot
  and synthetic press, HyperKey `set_hyperkey`, MediaKeys `set_media_key_claims` with event
  callback, power actions (sleep/lock/restart/shut down/log out), stay-awake assertions, paste into
  frontmost app, OS notifications, Vision OCR/barcode on image files, screen area selection,
  screen capture, screen recording start/stop, and `stop_plugin_resources` cleanup.
- Access to `&dyn PermissionsPort`.

- **Sole macOS implementation:** `crates/gary-macos` (`MacosPlatform`, `aarch64-apple-darwin` only,
  cached `OnceLock<SpiTable>`).
- **Compile-time enforcement:** Neither `gary-core`, `gary-script`, `gary-caps`, nor `gary-shell`
  depends on `gary-macos`. Only `crates/gary` instantiates `MacosPlatform` and injects
  `Arc<dyn Platform>` downward. When Apple changes a macOS API or SPI, only `crates/gary-macos`
  changes.
- **Hermetic testing:** Every crate above `gary-macos` injects `gary_types::platform::fake::FakePlatform`
  and runs the exact production code paths without touching the host Mac; `FakeMutation` captures
  every mutation for assertions.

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