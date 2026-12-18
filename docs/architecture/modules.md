# Modules and crate architecture

Gary targets latest macOS (26+) on Apple Silicon (`aarch64-apple-darwin`). Layers run strictly
downward. Every crate except `gary-macos` is `#![forbid(unsafe_code)]`, and **only `gary`** depends
on `gary-macos` (injecting `Arc<dyn Platform>` downward).

| Layer | Crate | Role | Platform |
|---|---|---|---|
| 1 | `gary-types` | Domain identifiers, geometry, color/WCAG contrast, hotkeys, `RestartBudget`, `Instant`/`WallTime`, flat `PermissionsPort`, single `Platform` mapper trait + `FakePlatform` | pure Rust |
| 2 | `gary-config` | `manifest.json` (v2), `shell.json`, `theme.json`, `palette.toml`, package sources, `GaryPaths`, atomic `SystemRestoreFile` | pure Rust |
| 3 | `gary-protocol` | NDJSON IPC messages, CLI command vocabulary, bounded `LineBuffer`, topic replay records | pure Rust |
| 4 | `gary-pkg` | Managed plugin package store (git, npm, local folder, atomic staging) | pure Rust |
| 5 | `gary-socket` | Single-thread `rustix` `poll` Unix domain socket server and client | unix |
| 6 | `gary-core` | Pure shell coordinator (`Shell`), `StateHub`, explicit state machines, `sim::SimHost` | pure Rust |
| 7 | `gary-script` | Per-slot `rune-psychoscript` VM lifecycle, `.psbc` precompile, `PollBudget` + `time_limit`, `Arc<Data>` host bridge, custom `HostNode`s | pure Rust |
| 8 | `gary-caps` | 32 capability controllers and `@gary/*` PsychoScript host module bindings against `Platform` + `PermissionsPort` | pure Rust |
| 9 | `gary-shell` | Rune host driver (5-section notched bar, prewarmed VMs, zero-alloc symbol cache, timer scheduler, IPC bridge) against `Platform` | pure Rust |
| 10 | `gary-macos` | The single macOS 27 Apple Silicon translation mapper implementing `Platform` + `PermissionsPort` (AppKit/SkyLight/DisplayServices/TCC/Vision) | macOS 27 arm64 |
| 11 | `gary` | Single executable composition root (`MacosPlatform` instantiation, CLI, `permissions`, `doctor`, `restore-after`, `supervise`, `app`) | macOS 27 arm64 |