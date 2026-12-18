# Events and Effects (`gary-core`)

`gary-core::Shell::step` is a total, deterministic transition function:

```text
Input { now: Instant, wall: WallTime, event: Event } -> Vec<Effect>
```

No I/O, no ambient clocks, no randomness, and no OS handles cross into `gary-core`.

## Input Events

| Category | Events |
|---|---|
| Lifecycle | `Started`, `ShutdownRequested`, `Timer(TimerId)` |
| Topology & Config | `DisplaysChanged`, `ConfigReloaded`, `WallpaperChanged`, `WallpaperBandSampled` |
| Plugin VMs (`M1`) | `VmLoaded`, `VmFailed` |
| Surfaces (`M2`) | `ShowSurface`, `HideSurface`, `SurfaceFocusLost`, `ClickOutside`, `UnhandledKey` |
| Bar Reveal (`M4`) | `TopEdgeEntered`, `MenuBarRevealSampled` |
| Topics (`M5`) | `TopicPublished`, `BeginReplay`, `EndReplay` |
| System Claims (`M6`) | `ClaimMenuBarHide`, `ReleaseMenuBarHide`, `ClaimDockReserve`, `ReleaseDockReserve` |
| Input (`M7`) | `HotkeyPressed`, `MediaKeyPressed` |
| Permissions (`M9`) | `PermissionsUpdated`, `OnboardingDismissed` |
| Telemetry & IPC (`M10`) | `FrameRecorded`, `IpcRequest` |

## Emitted Effects

Every external action is emitted as a plain data `Effect` value executed by `gary-shell` (in
production) or `gary_core::sim::SimHost` (in hermetic tests):

- Timers: `Effect::Timer(TimerCommand::Arm | Cancel)` carrying monotonic `Token`s.
- VMs: `StartVm`, `StopVm`, `NotifyPluginDisabled`.
- Surfaces & Bar: `MountSurface`, `ParkSurface`, `UnmountSurface`, `SetClickOutsideMonitor`,
  `RestoreAppFocus`, `SyncBuiltinBar`, `SampleWallpaperBand`, `SetBarContrastForeground`,
  `SetBarOverlayReveal`.
- Topics: `StartTopicFeed`, `StopTopicFeed`, `DeliverTopic`.
- System Claims: `ApplyMenuBarHidden`, `ApplyDockReserve`, `PersistSystemRestore`.
- Input & Onboarding & IPC: `DispatchHotkey`, `DispatchMediaKey`, `SummonOnboarding`, `IpcReply`,
  `Log`, `Exit`.