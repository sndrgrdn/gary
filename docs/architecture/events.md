# Events and Effects (`gary-core`)

`gary-core::Shell::step` is a total, deterministic transition function:

```text
Input { now: Instant, wall: WallTime, event: Event } -> Vec<Effect>
```

No I/O, no ambient clocks, no randomness, no permissions coupling, and no OS handles cross into `gary-core`.

## Input Events

| Category | Events |
|---|---|
| Lifecycle | `Started { own_pid, drives_system, displays, config, theme, catalog }`, `ShutdownRequested { exit }`, `Timer(TimerId)` |
| Topology & Config | `DisplaysChanged { displays, focused }`, `ConfigReloaded { config, theme, catalog }`, `ThemeApplied { theme }`, `WallpaperChanged`, `WallpaperBandSampled { display, average }` |
| Plugin VMs (`M1`) | `VmLoaded { slot, vm }`, `VmFailed { slot, vm, reason }` |
| Surfaces (`M2`) | `ShowSurface { address, origin, layer, focusable }`, `HideSurface { address }`, `SurfaceFocusLost { slot, surface, display }`, `ClickOutside` (unit), `UnhandledKey { slot, surface, display, key }` |
| Bar Reveal (`M4`) | `TopEdgeEntered { display, native_menu_bar_shown }`, `MenuBarRevealSampled { display, pointer_in_band, native_menu_bar_revealed }` |
| Topics (`M5`) | `TopicPublished { topic, value: TopicPayload }`, `BeginReplay { records: Vec<TopicRecord>, scoped_plugin }`, `EndReplay` |
| System Claims (`M6`) | `ClaimMenuBarHide { owner }`, `ReleaseMenuBarHide { owner }`, `ClaimDockReserve { owner, edge, size }`, `ReleaseDockReserve { owner }` |
| Input (`M7`) | `HotkeyPressed { hotkey }`, `RegisterPluginHotkey { slot, id, hotkey }`, `UnregisterPluginHotkey { slot, id }`, `MediaKeyPressed { key, down, repeat, modifiers }` |
| Telemetry & IPC (`M10`) | `FrameRecorded { duration_ns: u64 }`, `IpcRequest { id: RequestId, request: Request }` |

## Emitted Effects

Every external action is emitted as a plain data `Effect` value executed by `gary-shell` (via
`gary_types::Platform` in production) or `gary_core::sim::SimHost` (in hermetic tests):

- Timers: `Effect::Timer(TimerCommand::Arm { id, after } | Cancel(id))` carrying monotonic `Token`s
  and `TimerKind`s (`PluginRestart`, `SurfacePark`, `WallpaperResample`, `ReplayStep`).
- VMs: `StartVm { slot, vm, entry_point }`, `StopVm { slot, vm }`, `NotifyPluginDisabled { plugin, reason }`.
- Surfaces & Bar: `MountSurface`, `ParkSurface`, `UnmountSurface`, `SetClickOutsideMonitor(bool)`,
  `RestoreAppFocus(Pid)`, `SyncBuiltinBar`, `SampleWallpaperBand`, `SetBarContrastForeground`,
  `SetBarOverlayReveal { display, aside }`.
- Topics: `StartTopicFeed(Topic)`, `StopTopicFeed(Topic)`, `DeliverTopic { slot, topic, value: TopicPayload }`.
- System Claims: `ApplyMenuBarHidden(bool)`, `ApplyDockReserve(Option<(DockEdge, f64)>)`, `PersistSystemRestore(bool)`.
- Input: `RegisterHotkey { slot, id, hotkey }`, `UnregisterHotkey { slot, id }`,
  `SyncMediaKeys { keys: BTreeSet<MediaKey> }`, `DispatchHotkey { slot, id, hotkey }`,
  `DispatchMediaKey { slot, key, down, repeat, modifiers }`.
- IPC, logging & exit: `IpcReply { id, response }`, `Log { level, message }`, `Exit(ProcessExit)`.