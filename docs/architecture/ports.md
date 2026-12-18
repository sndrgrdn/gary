# Ports and Crate Boundaries

Dependencies strictly flow downward:

1. `gary-types` -> pure value types, WCAG contrast, hotkeys, `RestartBudget`, `InvariantViolation`.
2. `gary-config` -> `manifest.json` (v2), `shell.json`, `theme.json`, `palette.toml`, `PackageSource`, `GaryPaths`.
3. `gary-protocol` -> 25 NDJSON IPC commands, `LineBuffer`, `TopicRecord`, `ProcessExit`.
4. `gary-socket` -> `rustix` `poll`-based Unix domain NDJSON server/client (`0o600`, `SO_NOSIGPIPE`, 1 MiB cap).
5. `gary-pkg` -> pure `plan_sync`, deterministic `discover_plugins`, atomic `PackageStore`.
6. `gary-core` -> pure `M0..M11` state machines + `sim::SimHost`.
7. `gary-script` -> `rune-psychoscript` VM wrapper, `.psbc` precompilation, `@gary/*` host module registry, custom Rune `HostNode`s.
8. `gary-macos` -> all `unsafe` FFI/ObjC/SkyLight/IOKit/CoreAudio/AX/Vision bindings behind safe RAII handles.
9. `gary-caps` -> 32 capability controllers and `@gary/<name>` host bindings.
10. `gary-shell` -> Rune multi-display overlay host, built-in bar, toasts, and `Shell::step` driver.
11. `gary` -> single binary CLI, supervisor (`M11`), app daemon, `restore-after`, `grant-probe`.

Only `gary-macos` may contain `unsafe`. Every other crate enforces `#![forbid(unsafe_code)]`.