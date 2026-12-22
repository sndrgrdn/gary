# Host wiring (`gary-shell` and `gary`)

This reference describes how `crates/gary/src/main.rs` and `crates/gary-shell/src/live/mod.rs` wire `MacosPlatform`, `ShellDriver`, `TopicFeedScheduler`, `gary-socket`, `garyd.sock`, the 12 compiled-in Plugins, and both Gary Apps together.

## Composition root (`crates/gary`)

`crates/gary/src/main.rs` instantiates `Arc::new(MacosPlatform::new())` once and passes `Arc<dyn Platform>` into every command path:

- `doctor`, `permissions`, and `restore-after` call `Platform` or `PermissionsPort` directly (or query the running Shell over IPC when live).
- `plugin` reads and edits `shell.json` against `gary_plugins::builtin_plugins()`.
- `daemon` and `emit` speak to `garyd.sock` through `gary-client`.
- `login` manages the LaunchAgent login item.
- `supervise` runs `garyd` (reusing an existing Daemon when reachable) and `gary app` under M11 supervision.
- `app` launches `gary_shell::live::run_live_shell_with_bridge` with `Some(daemon_socket)` and attaches both `gary_launcher::attach_launcher_overlay` and `gary_theme::attach_theme_overlay`.
- `app --headless` runs `ShellDriver` over `gary-socket` with no Rune windowing loop.
- All other subcommands send NDJSON IPC requests to `gary.sock`.

Global path flags (`--config-dir`, `--root`, `--support-dir`, `--log`, `--socket`, and `--daemon-socket`) populate `GaryPaths` and the Daemon socket path.

## Live Shell startup sequence

`run_live_shell_with_bridge` runs these steps in order:

1. Bind the exclusive `gary-socket` IPC listener first so duplicate Shell instances return `ShellDriverError::AlreadyRunning` without touching desktop state.
2. Boot `ShellDriver` on the main UI thread with all 12 compiled-in Plugins from `gary-plugins`.
3. Install the push-wake callback and initialize `TopicFeedScheduler` with `platform.push_capabilities()`.
4. Connect `DaemonBridge` to `garyd.sock` (or stay `Standalone` when no socket path is passed) to receive `Theme` updates, bus actions, and publish Reserved Menu Bar Space.
5. Configure `App::windowless().keep_running()` with `GpuBudget { resident: 96 MiB, volatile: 128 MiB }`.
6. Invoke the `attach_overlays` closure to attach **Launcher** and **Theme Picker** using `LiveShellBridge`.
7. Spawn the `gary-scheduler` `Condvar` deadline thread, which wakes the UI thread through `AppHandle::wake()` only when a deadline expires.
8. Watch `config_dir` using `platform.watch_directory` (`kqueue` `EVFILT_VNODE` on macOS, with a `500 ms` polling fallback only when native watching is unavailable).
9. Enter `app.run()`, then clean up overlay guards, Media Key claims, scheduler thread, and watcher handle on exit.

## Topic scheduling and IPC

- `Platform::push_capabilities()` marks 7 Topics as push-driven at `0 Hz` polling on macOS: `NowPlaying`, `Battery`, `Focus`, `Audio`, `Brightness`, `WiFi`, and `Bluetooth`.
- `Clock` aligns its deadline strictly to the next local minute boundary.
- `NowPlaying` ticks elapsed time at `1 Hz` while playing and its Panel is open.
- `TopicFeedScheduler` deduplicates typed `TopicPayload` values before sending them into `gary-core`.
- `gary-socket` runs a single-thread non-blocking `poll` listener with per-phase deadlines, pipelined lines, and wakeable async replies.

## Overlay window levels

`MacosPlatform::window_level` maps `SurfaceLayer` to integer macOS window levels:

- `SurfaceLayer::Desktop`: `-2_147_483_623`
- `SurfaceLayer::Below`: `-1`
- `SurfaceLayer::Normal`: `0`
- `SurfaceLayer::Top`: `24`
- `SurfaceLayer::Overlay`: `25`
- `SurfaceLayer::Notch`: `26`

The Menu Bar runs at level `26` and drops to `23` while revealing the System Menu Bar. **Theme Picker** uses level `25` (`Notch - 1`), and **Launcher** uses level `27` (`Notch + 1`).
