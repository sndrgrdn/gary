# State machines

This reference catalogs the explicit state machines in `gary-core` and across runtime crates.

Every phased state machine encodes modes in one `enum` carrying only the data valid for that phase and exposes `check_invariants` to verify structural rules.

## Core machines (`gary-core`)

`gary-core` numbers its machines M0 through M11. M1 (fake VM lifecycle) and M6 (`SystemClaims`) were removed. M8 and M9 were reserved for Permissions, which now live in `PermissionsPort`.

| ID | Type | States or structure | Responsibility |
| --- | --- | --- | --- |
| M0 | `Shell` (`shell.rs`) | `ShellPhase`: `Booting`, `Running`, `ShuttingDown` | Root coordinator for config, Theme, Plugin catalog, request routing, and cross-machine invariant checks. |
| M2 | `SurfaceManager` (`surfaces.rs`) | `MountState`: `Mounted { layer, focusable, rect }`, `Parked { token }` (absent means unmounted) | Per-`(PluginId, SurfaceName, DisplayId)` mount lifecycle, 60-second park TTL, click-outside handling, and focus restoration. |
| M3 | `BarController` (`bar.rs`) | `enabled`, `background`, `theme_fg`, `height`, `displays`, `contrast_fg`, `resample_timers` | Built-in five-section Menu Bar enablement, height sync, and WCAG AAA 7:1 contrast resampling. |
| M4 | `MenuBarReveal` (`bar.rs`) | `RevealPhase`: `Aside { native_was_shown }` (absent means covering) | Moves the Menu Bar aside on top-edge hover to reveal the System Menu Bar. Driven by `TopEdgeEntered` and `MenuBarRevealSampled`. |
| M5 | `StateHub` (`state_hub.rs`) | `subscribers`, `plugin_topics`, `running_feeds`, `live_latest` | Ref-counted Topic subscriptions (start on 0 to 1, stop on 1 to 0) and latest-value cache per Topic. |
| M7 | `InputGates` (`input_gates.rs`) | `active`, `media_targets`, `emitted_media_keys` | Routes Media Keys strictly to active Plugins and emits delta `SyncMediaKeys` effects. |
| M10 | `Diagnostics` (`diagnostics.rs`) | `trace: VecDeque<TraceEntry>` (max `256`), `next_seq` | Bounded event trace ring queried by `gary trace`. |
| M11 | `Supervisor` (`supervisor.rs`) | `SupervisorState`: `Stopped`, `Running`, `PausedForRestart`, `Terminated(ProcessExit)` | Supervises `gary app` with a 1-second crash pause and `RestartBudget::default_budget()`. `Terminated` is absorbing. |

## Runtime and host machines

These machines live outside `gary-core` to keep OS, socket, Daemon, Plugin, and Gary App phases explicit:

| Machine | Location | States | Contract |
| --- | --- | --- | --- |
| `HyperKeyGate` (`HyperKeyState`) | `gary-types/src/input/hyperkey.rs` | `Released`, `Tapping`, `Held`, `AwaitingCapsLockLoopback` | Pure chord and tap classifier driven by `gary-macos` event taps. |
| `PermissionState` | `gary-types/src/permissions.rs` | `Granted`, `Denied`, `NotDetermined`, `Unavailable` | Authorization state for `Accessibility`, `Automation`, `Bluetooth`, and `Location`. |
| `ClientPhase` | `gary-socket/src/server.rs` | `Reading`, `WaitingReply { request_id, started_at }`, `Writing { buf, offset }` | Non-blocking socket client phase with per-phase deadlines and pipelined lines. |
| `ThemeState` | `garyd-core/src/core.rs` | `Committed { theme }`, `Previewing { committed, preview, owner }` | Prevents stuck preview state in `garyd` by tying previews to a single `ClientId`. |
| `SyncState<T>` | `garyd/src/effects.rs` | `InSync`, `Failed { desired, attempts, next_retry_at }` | Self-timed retry state for Daemon OS mutations (`HyperKey` and `Hotkey` sync). |
| `ReconnectStateMachine` (`ConnectionState`) | `gary-client/src/state.rs` | `Connecting { attempt }`, `Connected { client_id, connected_at, attempt }`, `Reconnecting { attempt, backoff }`, `Stopped` | Capped exponential backoff from `100 ms` to `5 s`, resetting after `1 s` of healthy uptime. |
| `HotkeyClaimState` | `gary-client/src/supervisor.rs` | `None`, `Pending`, `RetryScheduled`, `Claimed`, `Failed` | Tracks fenced claim retries for client-requested global Hotkeys on `garyd`. |
| `ProcessPhase` | `gary-shell/src/driver/state.rs` | `Running`, `Exiting(ProcessExit)` | Shell driver exit phase. |
| `BarDismiss` | `gary-shell/src/driver/state.rs` | `Idle`, `Armed { at, addresses }` | Prevents reopening a Panel immediately after clicking its active Menu Bar Item dismissed it. |
| `ThemeSource` | `gary-shell/src/driver/state.rs` | `Disk`, `DaemonPreview` | Holds live preview authority while `preview` is true so config watches do not overwrite uncommitted previews. |
| `SyncState<T>` | `gary-shell/src/driver/state.rs` | `InSync { applied }`, `Failed { desired, error }` | Tracks desired versus applied Media Key claims for retry once Accessibility is granted. |
| `BuiltinBar` | `gary-shell/src/live/mod.rs` | `Disabled`, `Enabled { overlays: BTreeMap<DisplayId, BarOverlay> }` | Owns one Rune Menu Bar handle per active Display. `Disabled` owns no handles. |
| `SurfaceOverlay` | `gary-shell/src/live/mod.rs` | `Parked { handle, focusable }`, `Mounted { handle, focusable }` | Recreates the Rune handle when `focusable` changes so key policy matches the mount. |
| `PointerMonitor` | `gary-shell/src/live/mod.rs` | `Pending`, `Active(Box<dyn Any>)`, `Failed(String)` | Retries desktop pointer subscription after Accessibility is granted. |
| `SchedulerState` | `gary-shell/src/scheduler.rs` | `Running { next_wake }`, `Shutdown` | `Shutdown` is terminal and ignores further `set_deadline` calls. |
| `BridgeState` | `gary-shell/src/daemon_bridge.rs` | `Standalone`, `Supervised`, `Closed` | Optional non-blocking bridge to `garyd.sock` for live Theme sync and Reserved Menu Bar Space updates. |
| `LauncherMachine` (`LauncherPhase`) | `gary-launcher/src/state.rs` | `Hidden`, `Open { query, selection, results, selected, confirming }` | Pure **Launcher** state machine with UTF-8 editing, bounded results, two-step destructive confirmations, and data effects. |
| `ThemePickerState` | `gary-theme/src/state.rs` | `Hidden`, `Open`, `Closing` (with monotonic `close_token`) | Pure cover-flow **Theme Picker** machine with wrap-around navigation, live preview revert, stale close rejection, and wallpaper cycling. |
| `DesktopWallpaperMachine` (`WallpaperPhase`) | `gary-macos/src/desktop_wallpaper/state.rs` | `Idle`, `Decoding`, `Transitioning`, `Releasing`, `Dormant` | Virtual desktop wallpaper layer with generation coalescing, rollback on decode failure, and `1500 ms` post-sync auto-release. |
| `IntroPlaybackMachine` (`IntroPhase`) | `gary-macos/src/desktop_wallpaper/intro_state.rs` | `Idle`, `Fetching`, `Playing` | Lazy one-shot muted intro `.mp4` playback over the static wallpaper layer. |
| `CompanionSupervisor` (`CompanionState`) | `gary/src/supervise.rs` | `Stopped`, `External`, `Running`, `BackingOff { retry_at }`, `GaveUp` | Supervises `garyd` inside `gary supervise` while reusing an externally running Daemon when present. |

Plugin modules in `crates/gary-plugins/src/` also model local phases directly: `ScanPhase` (`network.rs`), `DiscoveryPhase` (`bluetooth.rs`), `AirplayPhase` and `ScrubPhase` (`audio.rs`), `OsdState` (`osd.rs`), `MonitorState` (`monitor.rs`), `ClockState` (`clock.rs`), and `NowPlayingState` (`now_playing.rs`).
