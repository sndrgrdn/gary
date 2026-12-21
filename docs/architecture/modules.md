# Modules and crate architecture

Gary targets macOS 27.3+ on Apple Silicon (`aarch64-apple-darwin`). Layers run strictly
downward. Every crate except `gary-macos` is `#![forbid(unsafe_code)]`, and **only `gary`** depends
on `gary-macos` (injecting `Arc<dyn Platform>` downward).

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
| 9 | `gary-script` | Per-slot `rune-psychoscript` VM lifecycle, `.psbc` precompile, `PollBudget` + `time_limit`, `Arc<Data>` host bridge, `@gary/storage`, custom `HostNode`s | pure Rust |
| 10 | `gary-caps` | 32 capability controllers and `@gary/*` PsychoScript host module bindings against `Platform` + `PermissionsPort` | pure Rust |
| 11 | `gary-shell` | Rune host driver (5-section notched bar, prewarmed VMs, zero-alloc symbol cache, `TopicFeedScheduler`, IPC bridge, `headless` layout/CPU PNG subsystem, `.wasm` plugin check) against `Platform` | pure Rust |
| 12 | `gary-macos` | The single macOS 27.3 Apple Silicon translation mapper implementing `Platform` + `PermissionsPort` (AppKit/SkyLight/DisplayServices/TCC/Vision) | macOS 27.3 arm64 |
| 13 | `gary` | Single executable composition root (`MacosPlatform` instantiation, CLI, `permissions`, `doctor`, `restore-after`, `supervise`, `app`) | macOS 27.3 arm64 |
| test | `gary-tear` | `tear-host` Tear models for stateful/concurrent subsystems (`shell-surfaces`, `shell-deep`, `shell-boot`, `shell-driver`, `socket-race`, `pkg-store`, `script-vm`, `caps-files`), run via `just tear` | pure Rust (dev/test) |

`gary-shell::headless` runs Rune's real layout, text shaping, and `CpuPainter` CPU rasterizer
in-process with no GPU, WindowServer, or Screen Recording permission. It is shared by `gary tree`,
`gary capture`, `gary plugin check --tree/--png`, and headless layout regression tests.

`gary-tear` is a dev/test-only workspace member hosting the eight Tear model binaries; Tear
property tests (`tear-pbt`) stay in `[dev-dependencies]` under each crate's test suite, and
`tear-host` appears only in `gary-tear`.