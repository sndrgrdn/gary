# Modules and crate architecture

This reference lists the workspace crates in `Cargo.toml`, their dependency layer, and their platform boundary.

Gary targets macOS 27.3 and later on Apple Silicon (`aarch64-apple-darwin`). Dependencies point strictly downward. Every crate except `gary-macos` declares `#![forbid(unsafe_code)]`. Only `gary` and `garyd` depend on `gary-macos`, and `gary` injects `Arc<dyn Platform>` downward.

## Workspace crates

Read `Cargo.toml` for the authoritative workspace member list:

| Layer | Crate | Role | Platform |
| --- | --- | --- | --- |
| 1 | `gary-types` | Domain identifiers, geometry, color and WCAG contrast, Hotkeys, Media Keys, `HyperKeyGate`, typed `TopicPayload`, `RestartBudget`, `Instant`, `WallTime`, `PermissionsPort`, `Platform`, and `FakePlatform`. | Pure Rust |
| 2 | `gary-config` | `manifest.json`, `shell.json`, `theme.json`, `palette.toml`, `GaryPaths`, and atomic `SystemRestoreFile`. | Pure Rust |
| 3 | `gary-protocol` | NDJSON IPC messages, CLI command vocabulary, bounded `LineBuffer`, and exit codes. | Pure Rust |
| 4 | `gary-socket` | Single-thread `rustix` `poll` Unix domain socket listener and client. | Unix |
| 5 | `gary-core` | Pure Shell coordinator (`Shell`), `StateHub`, explicit state machines, and `sim::SimHost`. | Pure Rust |
| 6 | `garyd-core` | Pure deterministic Daemon state machine, `keys.toml` parser, and `garyd` NDJSON wire protocol. | Pure Rust |
| 7 | `gary-client` | Persistent NDJSON Unix domain socket client for `garyd` with reconnect backoff. | Unix |
| 8 | `gary-plugin-sdk` | Pure-Rust SDK for compiled-in Plugins: `GaryPlugin`, typed `Surface` and `Timer` keys, `RequestId`, recursive `UiTree`, `DynPluginSlot`, `PluginPresence`, and crate-local `clippy.toml`. | Pure Rust |
| 9 | `gary-plugins` | Registry of compiled-in Plugins registered through `BuiltinPlugin::of::<P>()`, enforced by crate-local `clippy.toml`. | Pure Rust |
| 10 | `gary-ui` | Shared Tinted Glass Rune UI kit used by `gary-shell`, `gary-launcher`, `gary-theme`, `gary-equalizer`, and `gary-camera`. | Pure Rust |
| 11 | `gary-shell` | Rune host driver: Menu Bar, compiled-in Plugin hosting, `run_live_shell_with_bridge`, `LiveShellBridge`, `ui_lower`, symbol cache, `TopicFeedScheduler`, IPC bridge, and `headless` CPU layout and PNG rendering. | Pure Rust |
| 12 | `gary-launcher` | **Launcher** Gary App: fuzzy search, math evaluator, conversions, ECB FX cache, frecency store, `LauncherMachine`, and Rune attachment via `LiveShellBridge`. | Pure Rust |
| 12 | `gary-theme` | **Theme Picker** Gary App: deterministic catalog, cover-flow layout, `ThemePickerState`, Rune deck and caption pill, target sync worker, and Rune attachment via `LiveShellBridge`. | Pure Rust |
| 12 | `gary-equalizer` | **Equalizer** Gary App: measurement-derived presets, 10-band graphic and parametric editing, AutoEQ parser, per-output profile store, `EqualizerMachine`, and Rune attachment via `LiveShellBridge`. | Pure Rust |
| 12 | `gary-camera` | **Camera** Gary App: live AVFoundation webcam preview, horizontal mirroring, camera switching, Copy/Save Photo, `CameraMachine`, and Rune attachment via `LiveShellBridge`. | Pure Rust |
| 13 | `gary-macos` | Sole macOS 27.3 Apple Silicon implementation of `Platform` and `PermissionsPort`. | macOS 27.3 arm64 |
| 14 | `garyd` | Headless Daemon for the Hyper Key, global Hotkeys, Reserved Menu Bar Space, and live Theme bus. | macOS 27.3 arm64 |
| 15 | `gary` | Composition root instantiating `MacosPlatform`, parsing CLI flags, supervising `garyd` and `gary app`, and attaching `gary-launcher`, `gary-theme`, `gary-equalizer`, and `gary-camera` via `run_live_shell_with_bridge`. | macOS 27.3 arm64 |
| test | `gary-tear` | Test binary serving `tear-host` models for `just tear` and `just tear-model <id>`. | Pure Rust (test) |

## Shared rendering and testing crates

- `gary-shell::headless` runs Rune layout, text shaping, and `CpuPainter` rasterization in process without a GPU, WindowServer, or Screen Recording Permission. `gary tree`, `gary capture`, and layout checks share it.
- `gary-ui` is shared by `gary-shell`, `gary-launcher`, `gary-theme`, `gary-equalizer`, and `gary-camera` (plus `gary-tear` in tests).
- `gary-tear` serves all Tear models from `crates/gary-tear/src/main.rs`. Tear property tests (`tear-pbt`) stay in `[dev-dependencies]` of each crate, and `tear-host` appears only in `gary-tear`.
