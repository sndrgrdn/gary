# Modules and crate architecture

Layers run strictly downward. Every crate except `gary-macos` is `#![forbid(unsafe_code)]`.

| Layer | Crate | Role | Platform |
|---|---|---|---|
| 1 | `gary-types` | Domain identifiers, geometry, color/WCAG contrast, hotkeys, media/hyper keys, `RestartBudget`, `Instant`/`WallTime`, `InvariantViolation` | any |
| 2 | `gary-config` | `manifest.json` (v2), `shell.json`, `theme.json`, `palette.toml`, package sources, `GaryPaths` | any |
| 3 | `gary-protocol` | NDJSON IPC messages, CLI command vocabulary, bounded `LineBuffer`, topic replay records | any |
| 4 | `gary-pkg` | Managed plugin package store (git, npm, local folder, atomic staging) | any |
| 5 | `gary-socket` | Single-thread `rustix` `poll` Unix domain socket server and client | unix |
| 6 | `gary-core` | Shell coordinator (`Shell`), `StateHub`, explicit state machines `M0..M11`, `Observe`/`Request` ports, `sim` fake macOS | any |
| 7 | `gary-macos` | All `objc2`/FFI/AppKit/SkyLight/IOKit/CoreAudio/AX/Vision wrappers, `dlsym` private-symbol table, SF Symbol rasterizer | macOS |
| 8 | `gary-caps` | 32 capability controllers and `@gary/*` PsychoScript host module bindings | macOS |
| 9 | `gary-script` | Per-slot `rune-psychoscript` VM lifecycle, off-thread `.psbc` precompile, `PollBudget` + `time_limit` watchdog, custom `HostNode`s | any |
| 10 | `gary-shell` | Rune host driver (`OverlaySpec`/`OverlayHandle`, `El::system_material`, 5-section notched bar, toasts, IPC bridge) | macOS |
| 11 | `gary` | Single executable (`gary` CLI, `flock` supervisor, `Gary.app` daemon, `restore-after`, `grant-probe`) | macOS |