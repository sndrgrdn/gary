# State machines

This reference catalogs the explicit state machines in `gary-core` and across runtime crates.

Every phased state machine encodes modes in one `enum` carrying only the data valid for that phase and exposes `check_invariants` to verify structural rules.

## Core machines (`gary-core`)

`gary-core` keeps its original M-numbering. M1 (fake VM lifecycle) and M6 (`SystemClaims`) were removed. M8 and M9 were reserved for Permissions, which now live in `PermissionsPort`.

| ID | Type | States or structure | Responsibility |
| --- | --- | --- | --- |
| M0 | `Shell` (`shell.rs`) | `ShellPhase`: `Booting`, `Running`, `ShuttingDown` | Root coordinator for config, Theme, Plugin catalog, request routing, and cross-machine invariant checks. |
| M2 | `SurfaceManager` (`surfaces.rs`) | `MountState`: `Mounted`, `Parked` (absent means unmounted) | Per-Surface mount lifecycle, park TTL expiration, click-outside handling, and focus restoration. |
| M3 | `BarController` (`bar.rs`) | Built-in Menu Bar state and resample timers | Menu Bar enablement, height sync, and WCAG AAA 7:1 contrast resampling. |
| M4 | `MenuBarReveal` (`bar.rs`) | `RevealPhase`: `Aside` (absent means covering) | Moves the Menu Bar aside on top-edge hover to reveal the System Menu Bar. Driven by `TopEdgeEntered` and `MenuBarRevealSampled`. |
| M5 | `StateHub` (`state_hub.rs`) | Subscriptions, running Topics, and latest cache | Ref-counted Topic subscriptions and latest-value cache per Topic. |
| M7 | `InputGates` (`input_gates.rs`) | Active Plugins, targets, and emitted Media Keys | Routes Media Keys strictly to active Plugins and emits delta `SyncMediaKeys` effects. |
| M10 | `Diagnostics` (`diagnostics.rs`) | Bounded trace ring | Event trace ring queried by `gary trace`. |
| M11 | `Supervisor` (`supervisor.rs`) | `SupervisorState`: `Stopped`, `Running`, `PausedForRestart`, `Terminated` | Supervises `gary app` with crash pause and `RestartBudget`. `Terminated` is absorbing. |

## Runtime and host machines

These machines live outside `gary-core` to keep OS, socket, Daemon, Plugin, and Gary App phases explicit:

| Machine | Location | States | Contract |
| --- | --- | --- | --- |
| `HyperKeyGate` (`HyperKeyState`) | `gary-types/src/input/hyperkey.rs` | `Released`, `Tapping`, `Held`, `AwaitingCapsLockLoopback` | Pure chord and tap classifier driven by `gary-macos` event taps. |
| `PermissionState` | `gary-types/src/permissions.rs` | `Granted`, `Denied`, `NotDetermined`, `Unavailable` | Authorization state for each grant in `Permission::ALL`. |
| `ClientPhase` | `gary-socket/src/server.rs` | `Reading`, `WaitingReply`, `Writing` | Non-blocking socket client phase with per-phase deadlines and pipelined lines. |
| `ThemeState` | `garyd-core/src/core.rs` | `Committed`, `Previewing` | Prevents stuck preview state in `garyd` by tying previews to a single `ClientId`. |
| `SyncState<T>` | `garyd/src/effects.rs` | `InSync`, `Failed` | Self-timed retry state for Daemon OS mutations (`HyperKey` and `Hotkey` sync). |
| `ReconnectStateMachine` (`ConnectionState`) | `gary-client/src/state.rs` | `Connecting`, `Connected`, `Reconnecting`, `Stopped` | Capped exponential backoff that resets after healthy uptime. |
| `HotkeyClaimState` | `gary-client/src/supervisor.rs` | `None`, `Pending`, `RetryScheduled`, `Claimed`, `Failed` | Tracks fenced claim retries for client-requested global Hotkeys on `garyd`. |
| `ProcessPhase` | `gary-shell/src/driver/state.rs` | `Running`, `Exiting` | Shell driver exit phase. |
| `BarDismiss` | `gary-shell/src/driver/state.rs` | `Idle`, `Armed` | Prevents reopening a Panel immediately after clicking its active Menu Bar Item dismissed it. |
| `ThemeSource` | `gary-shell/src/driver/state.rs` | `Disk`, `DaemonPreview` | Holds live preview authority so config watches do not overwrite uncommitted previews. |
| `SyncState<T>` | `gary-shell/src/driver/state.rs` | `InSync`, `Failed` | Tracks desired versus applied Media Key claims for retry once Accessibility is granted. |
| `BuiltinBar` | `gary-shell/src/live/mod.rs` | `Disabled`, `Enabled` | Owns one Rune Menu Bar handle per active Display. `Disabled` owns no handles. |
| `SurfaceOverlay` | `gary-shell/src/live/mod.rs` | `Parked`, `Mounted` | Recreates the Rune handle when `focusable` changes so key policy matches the mount. |
| `PointerMonitor` | `gary-shell/src/live/mod.rs` | `Pending`, `Active`, `Failed` | Retries desktop pointer subscription after Accessibility is granted. |
| `SchedulerState` | `gary-shell/src/scheduler.rs` | `Running`, `Shutdown` | `Shutdown` is terminal and ignores further `set_deadline` calls. |
| `BridgeState` | `gary-shell/src/daemon_bridge.rs` | `Standalone`, `Supervised`, `Closed` | Optional non-blocking bridge to `garyd.sock` for live Theme sync and Reserved Menu Bar Space updates. |
| `LauncherMachine` (`LauncherPhase`, `LauncherSubView`) | `gary-launcher/src/state/mod.rs` | `Hidden`, `Open` (`Root`, `Emoji`, `Schedule`, `CalcHistory`) | Pure **Launcher** state machine with Raycast-style ranking, learned query terms, favorites, math/conversions/dates/history, Unicode 17 **Emoji & Symbols**, **My Schedule** with Next Meeting, and data effects. |
| `ThemePickerState` | `gary-theme/src/state.rs` | `Hidden`, `Open`, `Closing` | Pure cover-flow **Theme Picker** machine with wrap-around navigation, live preview revert, token-gated close completion, and wallpaper cycling. |
| `EqualizerMachine` (`EqualizerPhase`) | `gary-equalizer/src/state.rs` | `Hidden`, `Open` | Pure **Equalizer** machine with per-output profile auto-switching, curated presets, 10-band graphic EQ, parametric editing, A/B comparison, and AutoEQ import. |
| `CameraMachine` (`CameraPhase`) | `gary-camera/src/state.rs` | `Hidden`, `Open` | Pure **Camera** webcam previewer machine with capture lifecycle, resolution presets, Video Effects, Center Stage, framing guides, digital zoom/rotation/flip, Copy/Save Photo, and immediate stop-on-hide. |
| `DesktopWallpaperMachine` (`WallpaperPhase`) | `gary-macos/src/desktop_wallpaper/state.rs` | `Idle`, `Decoding`, `Transitioning`, `Releasing`, `Dormant` | Virtual desktop wallpaper layer with generation coalescing, rollback on decode failure, and post-sync auto-release. |
| `IntroPlaybackMachine` (`IntroPhase`) | `gary-macos/src/desktop_wallpaper/intro_state.rs` | `Idle`, `Fetching`, `Playing` | Lazy one-shot muted intro `.mp4` playback over the static wallpaper layer. |
| `CompanionSupervisor` (`CompanionState`) | `gary/src/supervise.rs` | `Stopped`, `External`, `Running`, `BackingOff`, `GaveUp` | Supervises `garyd` inside `gary supervise` while reusing an externally running Daemon when present. |

Plugin modules in `crates/gary-plugins/src/` also model local phases directly: `AgentsState` (`agents.rs`), `ScanPhase` (`network.rs`), `DiscoveryPhase` (`bluetooth.rs`), `AirplayPhase` and `ScrubPhase` (`audio.rs`), `OsdState` (`osd.rs`), `MonitorState` (`monitor.rs`), `ClockState` (`clock.rs`), and `NowPlayingState` (`now_playing.rs`).
