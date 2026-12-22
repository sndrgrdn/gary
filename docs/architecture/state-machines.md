# State machines of Gary (`gary-core`)

Every phased behaviour in `gary-core` is an explicit, total state machine checked by
`check_invariants(&self) -> Result<(), InvariantViolation>`. Permissions are intentionally outside
`gary-core` in their own dedicated flat `PermissionsPort` layer, completely decoupled from plugin
manifests and capability catalogs. The numbering jumps from M7 to M10 because M8/M9 were reserved
for the onboarding/permissions flow, which now lives in `PermissionsPort` (`gary-types::permissions`
+ `gary-macos`) instead of `gary-core`.

| ID | Machine | Responsibility |
|---|---|---|
| M0 | `Shell` | Root lifecycle (`Booting`, `Running`, `ShuttingDown`), single source of truth for config/theme/catalog, request routing, cross-machine invariant gate |
| M1 | _(removed)_ | Deleted with fake VM lifecycle; each enabled `PluginId` owns one compiled-in `SlotRuntime` instantiated directly by `ShellDriver::sync_active_plugins` |
| M2 | `SurfaceManager` | Per-`(SlotKey, SurfaceName, DisplayId)` `Mounted`/`Parked { token }` lifecycle, 60s park TTL, menu click-outside monitoring, previous-app focus restore |
| M3 | `BarController` | Builtin 5-section notch-aware bar enablement (yields to custom `bar` plugin), bar height sync, clear-bar WCAG AAA 7:1 contrast tinting and wallpaper resample schedule |
| M4 | `MenuBarReveal` | Per-display logical `Aside { native_was_shown }` reveal state on top-edge hover; purely event-driven from `TopEdgeEntered` and `MenuBarRevealSampled` (no poll timer) |
| M5 | `StateHub` | Ref-counted topic subscriptions (start feed 0->1, stop + clear 1->0), typed `TopicPayload` change deduplication, latest-live cache isolated from replay, global and scoped replay sessions with net feed transitions |
| M6 | `SystemClaims` | Ref-counted menu-bar hide, typed `DockEdge` dock reservation, crash-restore persistence trigger |
| M7 | `InputGates` | Unified manifest + dynamic hotkey routing and media-key routing restricted strictly to `Running` slots, emitting delta `RegisterHotkey`/`UnregisterHotkey`/`SyncMediaKeys` effects; no HyperKey machine inside `InputGates` |
| M10 | `Diagnostics` | Frame-timing ring (`FrameRecorded { duration_ns }`; p50/p95/p99/max) and bounded event trace ring |
| M11 | `Supervisor` | Child process supervision (`Stopped`, `Running`, `PausedForRestart`, `Terminated(ProcessExit)`), exit codes 75/76, 1s crash pause, `RestartBudget(5, 60s)` |

## Runtime host state machines

These live outside `gary-core` (in `gary-types`, `gary-shell`, `gary-socket`, `gary-client`,
`gary-ui`, or `gary`) and make host-only phases explicit.

| Machine | States / transitions | Contract |
|---|---|---|
| `HyperKeyGate` / `HyperKeyState` (`gary-types/src/input/hyperkey.rs`) | `Released`, `Tapping { since_ns }`, `Held`, `AwaitingCapsLockLoopback`; events `KeyDown`, `KeyUp`, `FlagsChanged`; decisions `Pass`, `Drop`, `Flags`, `Modifier`, `Tap`, `Remap` | Pure chord/tap state machine; `set_spec` resets an in-flight press when trigger/tap changes, `let_go` releases; invariants ensure tap states are configured; driven by `gary-macos` event tap |
| `SyncState<T>` (HyperKey, MediaKeys, Hotkeys in `gary-shell`) | `InSync { applied }` / `Failed { desired, error }` | Tracks desired vs actually applied host bindings. HyperKey uses newest-wins per-slot holds over `Option<HyperKeySpec>` and retries failed clears (`None`); MediaKeys uses `BTreeSet<MediaKey>` and retries failed empty-set clears; Hotkeys reconcile manifest + dynamic `(SlotKey, id)` registrations with `RegisterHotkey`/`UnregisterHotkey` deltas and retry failures |
| `DockAutohide` (`gary-shell`) | `NotOwned` / `Owned { prior: Option<bool> }` | Captures `prior` only on `NotOwned -> Owned` from an actual Dock autohide mutation (`ApplyDockReserve`); persists prior only while `Owned`; release restores once and returns to `NotOwned` |
| `BuiltinBar` (`gary-shell/src/live`) | `Disabled`, `Enabled { overlays: BTreeMap<DisplayId, BarOverlay> }` | Per-display bar handles keyed by `DisplayId` (display index resolved at render time); `Disabled` owns no handles |
| `SurfaceOverlay` (`gary-shell/src/live`) | `Parked { handle, focusable }`, `Mounted { handle, focusable }` | Recreates the handle when `focusable` flips so key policy and outside-press callbacks match the mount |
| `PointerMonitor` (`gary-shell/src/live`) | `Pending`, `Active(Box<dyn Any>)`, `Failed { error: String }` | Retries desktop pointer subscription when Accessibility is granted; `Active` owns the observer subscription |
| `SchedulerState` (`gary-shell/src/scheduler.rs`) | `Running { next_wake: Option<Instant>, fired: Option<Instant> }`, `Shutdown` | `Shutdown` is terminal and `set_deadline` is a no-op; background thread wakes Rune only for real deadlines or config changes |
| `ClientPhase` (`gary-socket/src/server.rs`) | `Reading`, `WaitingReply { request_id, started_at }`, `Writing { buf, offset }` | Multiplexed non-blocking socket client; async replies arrive via wakeable reply mailbox; per-phase deadlines bound waiting/writing; pipelined pending lines dispatch in order |
| `ThemeSource` (`gary-shell/src/driver/state.rs`) | `Disk`, `DaemonPreview` | Holds daemon live-preview override authority only while `preview == true` so background config watches never clobber uncommitted previews; commit/revert (`preview == false`) and explicit `ReloadConfig` restore `Disk` authority |
| `ReconnectStateMachine` (`gary-client/src/state.rs`) | `Connecting`, `Connected`, `Reconnecting { attempt, delay }`, `Stopped` | Deterministic `100ms -> 5s` capped exponential backoff resetting after `>= 1s` healthy uptime; invariants bound active handles and attempt/delay monotonicity |
| `PanelController` (`gary-ui/src/overlay.rs`) | `Running(Hidden \| Shown { focused })`, `Quitting` | Pure floating-overlay lifecycle; per-message visibility sync, focus-guarded blur dismissal, key forwarding gated on `Shown`, and post-quit event suppression |
| `LauncherMachine` / `LauncherPhase` (`gary-launcher/src/state.rs`) | `Hidden`, `Open { query, selection, results, selected, confirming }` | Deterministic launcher state machine; UTF-8 caret/select-all editing (`InsertText`, `Backspace`, `DeleteForward`, `DeleteWordBackward`, `ClearQuery`, caret motion, `SelectAll`), bounded result list (`<= 8`), blank-query clearing, selection clamping, two-step confirmation for destructive commands (`Restart`, `ShutDown`, `QuitGary`), copy-selected (`CopySelected`), and effects emitted as data (`Show`, `Hide`, `CopyClipboard`, `LaunchApp`, `RevealInFinder`, `RunCommand`, `SaveFrecency`) |
| `ThemePickerState` (`gary-theme/src/state.rs`) | `Hidden { active_id, next_close_token }`, `Open { active_id, query, selected, hovered_id, pressed_id, preview_active, next_close_token }`, `Closing { active_id, close_token, next_close_token, query, selected }` | Pure cover-flow theme switcher state machine; wrap-around navigation, type-to-filter with `Escape` clear-then-fade, hover/press tracking, immediate `ReleaseInput` + `220ms` `BeginFadeOut { token }` on dismiss/commit with stale `CloseFinished` rejection and cancel-on-reopen, live preview revert on dismiss, and `NextWallpaper` cycling |
| `DesktopWallpaperMachine` (`gary-macos/src/desktop_wallpaper/state.rs`) | `Idle`, `Decoding { generation, path, displayed }`, `Transitioning { path, pending_native_gen }`, `Releasing { path, release_token }`, `Dormant { path }` | Pure virtual desktop wallpaper layer state machine; monotonic generation coalescing, stale decode/release rejection, failure rollback, `1.5s` post-sync auto-release (deferred while intro `.mp4` plays) to zero idle windows, and on-demand reopen for switches or intro replays |
| `IntroPlaybackMachine` (`gary-macos/src/desktop_wallpaper/intro_state.rs`) | `Idle`, `Fetching { generation, wallpaper_path }`, `Playing { generation, intro_path }` | Pure lazy one-shot intro `.mp4` playback state machine; monotonic generation cancellation/stale rejection, offline fallback to static wallpaper, and clean teardown on end-of-item or display change |
| `ManagedDaemon` / `CompanionSupervisor` (`gary/src/supervise.rs`) | `Stopped`, `External`, `Running`, `BackingOff { retry_at }`, `GaveUp` | Supervises `garyd` only (reusing an externally running daemon when present); gates restarts with bounded exponential backoff (`1s..30s`) and `RestartBudget` |
