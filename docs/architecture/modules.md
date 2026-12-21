# Modules and crate architecture

Gary targets macOS 27.3+ on Apple Silicon (`aarch64-apple-darwin`). Layers run strictly
downward. Every crate except `gary-macos` is `#![forbid(unsafe_code)]` (`gary-plugin-sdk` is
`#![forbid(unsafe_code)]` on native builds and isolates `wit-bindgen` FFI shims under
`cfg(target_arch = "wasm32")`), and **only `gary`** depends on `gary-macos` (injecting
`Arc<dyn Platform>` downward).

| Layer | Crate | Role | Platform |
|---|---|---|---|
| 1 | `gary-types` | Domain identifiers, geometry, color/WCAG contrast, hotkeys/media keys, `HyperKeyGate`, typed `TopicPayload`, `RestartBudget`, `Instant`/`WallTime`, flat `PermissionsPort`, single `Platform` mapper trait + `FakePlatform`/`FakeMutation` | pure Rust |
| 2 | `gary-config` | `manifest.json` (v2), `shell.json`, `theme.json`, `palette.toml`, package sources, `GaryPaths`, atomic `SystemRestoreFile` | pure Rust |
| 3 | `gary-protocol` | NDJSON IPC messages, CLI command vocabulary, bounded `LineBuffer`, topic replay records | pure Rust |
| 4 | `gary-pkg` | Managed plugin package store (git, npm, local folder, atomic staging) | pure Rust |
| 5 | `gary-socket` | Single-thread `rustix` `poll` Unix domain socket server and client | unix |
| 6 | `gary-core` | Pure shell coordinator (`Shell`), `StateHub`, explicit state machines, `sim::SimHost` | pure Rust |
| 7 | `gary-plugin-sdk` | Straitjacket Rust SDK for Wasm Component plugins (`wit/gary.wit`, `GaryPlugin`, `Effects`; `testing` behind `test-support`; `#![forbid(unsafe_code)]` on native builds) | pure Rust / `wasm32-wasip2` |
| 8 | `gary-wasm` | Wasmtime Component Model host runtime, capability-gated WIT bindings, and `gary-ui` lowering (`#![forbid(unsafe_code)]`; headless PNG rasterization lives in `gary-shell::headless`) | pure Rust |
| 9 | `gary-script` | Legacy PsychoScript/TS VM runtime, pending removal (`#![forbid(unsafe_code)]`) | pure Rust |
| 10 | `gary-caps` | Legacy PsychoScript/TS capability controllers and `@gary/*` bindings, pending removal (`#![forbid(unsafe_code)]`) | pure Rust |
| 11 | `gary-shell` | Rune host driver (5-section notched bar, live `.wasm` plugin hosting and `.wasm` plugin check, prewarmed VMs, zero-alloc symbol cache, `TopicFeedScheduler`, IPC bridge, `headless` layout/CPU PNG subsystem) against `Platform` | pure Rust |
| 12 | `gary-macos` | The single macOS 27.3 Apple Silicon translation mapper implementing `Platform` + `PermissionsPort` (AppKit/SkyLight/DisplayServices/TCC/Vision) | macOS 27.3 arm64 |
| 13 | `gary` | Single executable composition root (`MacosPlatform` instantiation, CLI, `permissions`, `doctor`, `restore-after`, `supervise`, `app`) | macOS 27.3 arm64 |
| test | `gary-tear` | 14 `tear-host` Tear models served from one binary for stateful/concurrent subsystems (`shell-surfaces`, `shell-deep`, `socket-race`, `pkg-store`, `shell-driver`, `shell-driver-wasm`, `script-vm`, `caps-files`, `caps-spawn`, `script-storage`, `shell-boot`, `daemon-core`, `wasm-slot`, `wasm-aot-cache`), run via `just tear` | pure Rust (dev/test) |

`gary-shell::headless` runs Rune's real layout, text shaping, and `CpuPainter` CPU rasterizer
in-process with no GPU, WindowServer, or Screen Recording permission. It is shared by `gary tree`,
`gary capture`, `gary plugin check --tree/--png`, and headless layout regression tests.

`gary-tear` is a dev/test-only workspace member serving all 14 Tear models from one binary; Tear
property tests (`tear-pbt`) stay in `[dev-dependencies]` under each crate's test suite, and
`tear-host` appears only in `gary-tear`.