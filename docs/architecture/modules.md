# Modules and crate architecture

Gary targets macOS 27.3 and later on Apple Silicon (`aarch64-apple-darwin`). Layers run strictly
downward. Every crate except `gary-macos` is `#![forbid(unsafe_code)]`, and only `gary` and `garyd`
depend on `gary-macos` (`gary` injects `Arc<dyn Platform>` downward).

| Layer | Crate | Role | Platform |
|---|---|---|---|
| 1 | `gary-types` | Domain identifiers, geometry, color/WCAG contrast, hotkeys/media keys, `HyperKeyGate`, typed `TopicPayload`, `RestartBudget`, `Instant`/`WallTime`, flat `PermissionsPort`, single `Platform` mapper trait plus `FakePlatform`/`FakeMutation` | pure Rust |
| 2 | `gary-config` | `manifest.json` (v2), `shell.json`, `theme.json`, `palette.toml`, `GaryPaths`, atomic `SystemRestoreFile` | pure Rust |
| 3 | `gary-protocol` | NDJSON IPC messages, CLI command vocabulary, bounded `LineBuffer`, topic replay records | pure Rust |
| 4 | `gary-socket` | Single-thread `rustix` `poll` Unix domain socket server and client | unix |
| 5 | `gary-core` | Pure shell coordinator (`Shell`), `StateHub`, explicit state machines, `sim::SimHost` | pure Rust |
| 6 | `garyd-core` | Pure deterministic state machine, `keys.toml` parser, and NDJSON wire protocol for `garyd` | pure Rust |
| 7 | `gary-client` | Persistent NDJSON Unix-socket client for `garyd` with standalone `palette.toml` fallback | unix |
| 8 | `gary-plugin-sdk` | Pure-Rust straitjacket SDK for compiled-in plugins: re-exports `gary-types`, single exhaustive `GaryPlugin::step`, typed `Surface` and `Timer` keys, correlated `RequestId` async effects, recursive `UiTree`, `DynPluginSlot`, `testing::Harness` behind `test-support`, strict `clippy.toml` | pure Rust |
| 9 | `gary-plugins` | Strict built-in plugin registry (`gary.menu`; `BuiltinPlugin::of::<P>()` validates and registers plugins in one line), enforced by strict crate-local `clippy.toml` | pure Rust |
| 10 | `gary-ui` | Shared Tinted Glass Rune UI kit for native Rust clients (`gary-shell` and future overlays) | pure Rust |
| 11 | `gary-shell` | Rune host driver: 5-section notched bar, compiled-in `GaryPlugin` hosting, `run_live_shell_with_bridge` hook and `LiveShellBridge` (`src/live/bridge.rs`) for attached overlays, `src/ui_lower/` `UiTree` lowering, zero-alloc symbol cache, `TopicFeedScheduler`, IPC bridge, `headless` layout and CPU PNG subsystem against `Platform` | pure Rust |
| 12 | `gary-launcher` | Spotlight Tinted Glass launcher: pure math evaluator, smart conversions (`src/convert/`), cached ECB FX fetcher (`src/fx.rs`), atomic frecency store, fuzzy ranking, `LauncherMachine`, and Rune overlay (`src/overlay.rs`) attached via `LiveShellBridge` | pure Rust |
| 12 | `gary-theme` | Cover-flow Tinted Glass theme switcher: deterministic Gary/pristine catalog (`src/catalog.rs`), `Picker.swift`-parity geometry (`src/layout.rs`), `ThemePickerState` (`src/state.rs`), `Spring::smooth(0.35, 0.0)` Rune deck + `40pt` caption pill (`src/view.rs`), approved target sync worker (`src/targets.rs`), and overlay (`src/overlay.rs`) attached via `LiveShellBridge` | pure Rust |
| 13 | `gary-macos` | The single macOS 27.3 Apple Silicon translation mapper implementing `Platform` and `PermissionsPort` (AppKit/SkyLight/DisplayServices/TCC/Vision) | macOS 27.3 arm64 |
| 14 | `garyd` | Headless Hyper key, global hotkey, and live theme bus daemon | macOS 27.3 arm64 |
| 15 | `gary` | Single executable composition root (`MacosPlatform` instantiation, CLI, `permissions`, `doctor`, `restore-after`, `supervise`, `app` attaching `gary-launcher`) | macOS 27.3 arm64 |
| test | `gary-tear` | 6 `tear-host` Tear models served from one binary (`shell-surfaces`, `shell-deep`, `shell-boot`, `socket-race`, `daemon-core`, and `shell-driver` for native `GaryPlugin` plugins), run via `just tear` | pure Rust (dev/test) |

`gary-shell::headless` runs Rune's layout, text shaping, and `CpuPainter` CPU rasterizer in-process
with no GPU, WindowServer, or Screen Recording permission. It is shared by `gary tree`,
`gary capture`, and headless layout regression tests.

`gary-tear` is a dev/test-only workspace member serving all 6 Tear models from one binary. Tear
property tests (`tear-pbt`) stay in `[dev-dependencies]` under each crate's test suite, and
`tear-host` appears only in `gary-tear`.
