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
| M1 | `PluginSlots` | Per-`(PluginId, PluginKind)` VM lifecycle (`Stopped`, `Loading { vm }`, `Running { vm, reloading }`, `Failed { reason, restart_timer: Token }`, `Disabled { reason }`), keep-last-good hot reload, 1s restart timer, `RestartBudget(5, 60s)` |
| M2 | `SurfaceManager` | Per-`(SlotKey, SurfaceName, DisplayId)` `Mounted`/`Parked { token }` lifecycle, 60s park TTL, menu click-outside monitoring, previous-app focus restore |
| M3 | `BarController` | Builtin 5-section notch-aware bar enablement (yields to custom `bar` plugin), bar height sync, clear-bar WCAG AAA 7:1 contrast tinting and wallpaper resample schedule |
| M4 | `MenuBarReveal` | Per-display logical `Aside { native_was_shown }` reveal state on top-edge hover; purely event-driven from `TopEdgeEntered` and `MenuBarRevealSampled` (no poll timer) |
| M5 | `StateHub` | Ref-counted topic subscriptions (start feed 0->1, stop + clear 1->0), typed `TopicPayload` change deduplication, latest-live cache isolated from replay, global and scoped replay sessions with net feed transitions |
| M6 | `SystemClaims` | Ref-counted menu-bar hide, typed `DockEdge` dock reservation, crash-restore persistence trigger |
| M7 | `InputGates` | Unified manifest + dynamic hotkey routing and media-key routing restricted strictly to `Running` slots, emitting delta `RegisterHotkey`/`UnregisterHotkey`/`SyncMediaKeys` effects; no HyperKey machine inside `InputGates` |
| M10 | `Diagnostics` | Frame-timing ring (`FrameRecorded { duration_ns }`; p50/p95/p99/max) and bounded event trace ring |
| M11 | `Supervisor` | Child process supervision (`Stopped`, `Running`, `PausedForRestart`, `Terminated(ProcessExit)`), exit codes 75/76, 1s crash pause, `RestartBudget(5, 60s)` |

## Runtime host state machines

These live outside `gary-core` (in `gary-types`, `gary-shell`, `gary-script`, `gary-caps`, or
`gary-socket`) and make host-only phases explicit.

| Machine | States / transitions | Contract |
|---|---|---|
| `HyperKeyGate` / `HyperKeyState` (`gary-types/src/input/hyperkey.rs`) | `Released`, `Tapping { since_ns }`, `Held`, `AwaitingCapsLockLoopback`; events `KeyDown`, `KeyUp`, `FlagsChanged`; decisions `Pass`, `Drop`, `Flags`, `Modifier`, `Tap`, `Remap` | Pure chord/tap state machine; `set_spec` resets an in-flight press when trigger/tap changes, `let_go` releases; invariants ensure tap states are configured; driven by `gary-macos` event tap |
| `SyncState<T>` (HyperKey, MediaKeys, Hotkeys in `gary-shell`) | `InSync { applied }` / `Failed { desired, error }` | Tracks desired vs actually applied host bindings. HyperKey uses newest-wins per-slot holds over `Option<HyperKeySpec>` and retries failed clears (`None`); MediaKeys uses `BTreeSet<MediaKey>` and retries failed empty-set clears; Hotkeys reconcile manifest + dynamic `(SlotKey, id)` registrations with `RegisterHotkey`/`UnregisterHotkey` deltas and retry failures |
| `DockAutohide` (`gary-shell`) | `NotOwned` / `Owned { prior: Option<bool> }` | Captures `prior` only on `NotOwned -> Owned` from an actual Dock autohide mutation (`CapCommand::DockSetAutohide` or `ApplyDockReserve`); persists prior only while `Owned`; release restores once and returns to `NotOwned` |
| `BuiltinBar` (`gary-shell/src/live`) | `Disabled`, `Enabled { overlays: BTreeMap<DisplayId, BarOverlay> }` | Per-display bar handles keyed by `DisplayId` (display index resolved at render time); `Disabled` owns no handles |
| `SurfaceOverlay` (`gary-shell/src/live`) | `Parked { handle, focusable }`, `Mounted { handle, focusable }` | Recreates the handle when `focusable` flips so key policy and outside-press callbacks match the mount |
| `ToastOverlay` (`gary-shell/src/live`) | `Uncreated`, `Hidden { handle }`, `Visible { handle }` | `Visible` implies an existing shown handle; uncreated/hidden never report visible |
| `PointerMonitor` (`gary-shell/src/live`) | `Pending`, `Active(Box<dyn Any>)`, `Failed { error: String }` | Retries desktop pointer subscription when Accessibility is granted; `Active` owns the observer subscription |
| `SchedulerState` (`gary-shell/src/scheduler.rs`) | `Running { next_wake: Option<Instant>, fired: Option<Instant> }`, `Shutdown` | `Shutdown` is terminal and `set_deadline` is a no-op; background thread wakes Rune only for real deadlines or config changes |
| `PluginStorageEntry` (`gary-script/src/modules/storage.rs`) | `Unloaded`, `Clean(StorageMap)`, `Dirty { values, last_error }`, `Corrupt { error }` | Lazy load; mutations mark `Dirty`; `flush_storage` atomically writes temp+rename then returns `Clean` (or keeps `Dirty { last_error }` on failure); `Corrupt` surfaces errors and never overwrites the file; invariants bound keys to 512, lengths to 1..=256, and non-empty diagnostics |
| `ChildPhase` (`gary-caps/src/spawn.rs`) | `Running { child, stdin, readers }`, `Exited { status, readers, unread_stdout, unread_stderr }`, `Closed` | Non-blocking process lifecycle: observes exit without blocking on reader joins, retains bounded unread lines (512), always terminates the process group on kill/drop; invariants ensure pgid consistency and bounded queues |
| `ClientPhase` (`gary-socket/src/server.rs`) | `Reading`, `WaitingReply { request_id, started_at }`, `Writing { buf, offset }` | Multiplexed non-blocking socket client; async replies arrive via wakeable reply mailbox; per-phase deadlines bound waiting/writing; pipelined pending lines dispatch in order |
| `ThemeSource` (`gary-shell/src/driver/state.rs`) | `Disk`, `DaemonPreview` | Holds daemon live-preview override authority only while `preview == true` so background config watches never clobber uncommitted previews; commit/revert (`preview == false`) and explicit `ReloadConfig` restore `Disk` authority |
| `ReconnectStateMachine` (`gary-client/src/state.rs`) | `Connecting`, `Connected`, `Reconnecting { attempt, delay }`, `Stopped` | Deterministic `100ms -> 5s` capped exponential backoff resetting after `>= 1s` healthy uptime; invariants bound active handles and attempt/delay monotonicity |
| `PanelController` (`gary-ui/src/overlay.rs`) | `Running(Hidden \| Shown { focused })`, `Quitting` | Pure floating-overlay lifecycle; per-message visibility sync, focus-guarded blur dismissal, key forwarding gated on `Shown`, and post-quit event suppression |
| `ThemePickerState` (`gary-theme/src/state.rs`) | `Hidden { active_id }`, `Open { active_id, selected }`, `Previewing { active_id, selected }` | Explicit theme-picker lifecycle; `Previewing` invariant guarantees non-empty catalog and `catalog[selected].id != active_id`; navigating back onto `active_id` emits `SendRevert` and returns to `Open` |
| `ManagedCompanion` / `CompanionSupervisor` (`gary/src/supervise.rs`) | `Stopped`, `External`, `Running(Child)`, `BackingOff { retry_at }`, `GaveUp` | Full-stack companion supervision (`garyd`, `gary-launcher`, `gary-theme`); gates overlay spawn/respawn on `garyd` ping readiness with bounded exponential backoff (`1s..30s`) and `RestartBudget` |