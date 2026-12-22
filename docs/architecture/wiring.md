# Host wiring (`gary-shell` and `gary`)

This reference describes how `crates/gary/src/main.rs` and `crates/gary-shell/src/live/mod.rs` wire `MacosPlatform`, `ShellDriver`, `TopicFeedScheduler`, `gary-socket`, `garyd.sock`, compiled-in Plugins, and Gary Apps together. Read those source files for exact constants, GPU budgets, and polling fallbacks.

## Composition root (`crates/gary`)

`crates/gary/src/main.rs` instantiates `Arc::new(MacosPlatform::new())` once and passes `Arc<dyn Platform>` into every command path:

- `doctor`, `permissions`, and `restore-after` call `Platform` or `PermissionsPort` directly (or query the running Shell over IPC when live).
- `plugin` reads and edits `shell.json` against `gary_plugins::builtin_plugins()`.
- `daemon` and `emit` speak to `garyd.sock` through `gary-client`.
- `login` manages the LaunchAgent login item.
- `supervise` runs `garyd` (reusing an existing Daemon when reachable) and `gary app` under M11 supervision.
- `app` launches `gary_shell::live::run_live_shell_with_bridge` with `Some(daemon_socket)` and attaches `gary_launcher::attach_launcher_overlay`, `gary_theme::attach_theme_overlay`, `gary_equalizer::attach_equalizer_overlay`, and `gary_camera::attach_camera_overlay`.
- `app --headless` runs `ShellDriver` over `gary-socket` with no Rune windowing loop.
- All other subcommands send NDJSON IPC requests to `gary.sock`.

Global path flags populate `GaryPaths` and the Daemon socket path.

## Live Shell startup sequence

`run_live_shell_with_bridge` runs these steps in order:

1. Bind the exclusive `gary-socket` IPC listener first so duplicate Shell instances return `ShellDriverError::AlreadyRunning` without touching desktop state.
2. Boot `ShellDriver` on the main UI thread with the compiled-in Plugins from `gary-plugins`.
3. Install the push-wake callback and initialize `TopicFeedScheduler` with `platform.push_capabilities()`.
4. Connect `DaemonBridge` to `garyd.sock` (or stay `Standalone` when no socket path is passed) to receive `Theme` updates, bus actions, and publish Reserved Menu Bar Space.
5. Configure `App::windowless().keep_running()` with the Shell image GPU budget.
6. Invoke the `attach_overlays` closure to attach **Launcher**, **Theme Picker**, **Equalizer**, and **Camera** using `LiveShellBridge`.
7. Spawn the `gary-scheduler` `Condvar` deadline thread, which wakes the UI thread through `AppHandle::wake()` only when a deadline expires.
8. Watch `config_dir` using `platform.watch_directory` (`kqueue` `EVFILT_VNODE` on macOS, with a polling fallback only when native watching is unavailable).
9. Enter `app.run()`, then clean up attached guards, Media Key claims, scheduler thread, and watcher handle on exit.

## Topic scheduling and IPC

- `Platform::push_capabilities()` marks push-driven Topics on macOS so `TopicFeedScheduler` skips polling for them. Read `crates/gary-macos/src/feed_wake.rs` for the current bitmask.
- `Clock` aligns its deadline strictly to the next local minute boundary.
- `NowPlaying` ticks elapsed time while playing and its Panel is open.
- `TopicFeedScheduler` deduplicates typed `TopicPayload` values before sending them into `gary-core`.
- `gary-socket` runs a single-thread non-blocking `poll` listener with per-phase deadlines, pipelined lines, and wakeable async replies.

## Surface stacking

`MacosPlatform::window_level` in `crates/gary-macos/src/platform.rs` maps each `SurfaceLayer` to its macOS window level.

- The Menu Bar sits at `SurfaceLayer::Notch`, above the System Menu Bar.
- During top-edge reveal, the Shell lowers the Menu Bar below the System Menu Bar and restores it when the pointer leaves.
- **Theme Picker** sits just below the Menu Bar, **Equalizer** and **Camera** sit at the Panel level, and **Launcher** sits just above the Menu Bar.
