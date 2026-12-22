# Events and effects (`gary-core`)

This reference lists all 15 `Event` variants in `crates/gary-core/src/event.rs` and all 16 `Effect` variants in `crates/gary-core/src/effect.rs`.

`gary_core::Shell::step` is a total, deterministic transition function:

```text
Input { now: Instant, wall: WallTime, event: Event } -> Vec<Effect>
```

No file or network access, ambient clocks, randomness, Permission prompts, or OS handles enter `gary-core`.

## Input events

`Event` defines 15 variants:

| Category | Variant | Fields |
| --- | --- | --- |
| Lifecycle | `Started` | `own_pid`, `displays`, `config`, `theme`, `catalog` |
| Lifecycle | `Timer` | tuple `(TimerId)` |
| Lifecycle | `ShutdownRequested` | `exit: ProcessExit` |
| Topology and Theme | `DisplaysChanged` | `displays`, `focused` |
| Topology and Theme | `ConfigReloaded` | `config`, `theme`, `catalog` |
| Topology and Theme | `ThemeApplied` | `theme` |
| Topology and Theme | `WallpaperBandSampled` | `display`, `average` |
| Surfaces (M2) | `ShowSurface` | `address`, `origin`, `layer`, `focusable` |
| Surfaces (M2) | `HideSurface` | `address` |
| Surfaces (M2) | `ClickOutside` | unit variant |
| Menu Bar reveal (M4) | `TopEdgeEntered` | `display`, `native_menu_bar_shown` |
| Menu Bar reveal (M4) | `MenuBarRevealSampled` | `display`, `pointer_in_band`, `native_menu_bar_revealed` |
| Topics (M5) | `TopicPublished` | `topic`, `value: TopicPayload` |
| Media Keys (M7) | `MediaKeyPressed` | `key`, `down`, `repeat`, `modifiers` |
| IPC | `IpcRequest` | `id: RequestId`, `request: Request` |

## Emitted effects

`Effect` defines 16 variants returned as plain data for `gary-shell` or `gary_core::sim::SimHost` to execute:

| Category | Variant | Fields |
| --- | --- | --- |
| Timers | `Timer` | tuple `(TimerCommand)` (`Arm { id, after }` or `Cancel(id)`) |
| Surfaces (M2) | `MountSurface` | `plugin`, `surface`, `display`, `layer`, `focusable`, `rect` |
| Surfaces (M2) | `ParkSurface` | `plugin`, `surface`, `display` |
| Surfaces (M2) | `UnmountSurface` | `plugin`, `surface`, `display` |
| Surfaces (M2) | `RestoreAppFocus` | tuple `(Pid)` |
| Menu Bar (M3) | `SyncBuiltinBar` | `enabled`, `displays`, `background` |
| Menu Bar (M3) | `SetBarContrastForeground` | `display`, `color` |
| Menu Bar (M3) | `SampleWallpaperBand` | `display` |
| Menu Bar reveal (M4) | `SetBarOverlayReveal` | `display`, `aside` |
| Topics (M5) | `StartTopicFeed` | tuple `(Topic)` |
| Topics (M5) | `StopTopicFeed` | tuple `(Topic)` |
| Topics (M5) | `DeliverTopic` | `plugin`, `topic`, `value: TopicPayload` |
| Media Keys (M7) | `SyncMediaKeys` | `keys: BTreeSet<MediaKey>` |
| Media Keys (M7) | `DispatchMediaKey` | `plugin`, `key`, `down`, `repeat`, `modifiers` |
| IPC | `IpcReply` | `id: RequestId`, `response: Response` |
| Exit | `Exit` | tuple `(ProcessExit)` |

`TimerKind` in `crates/gary-core/src/timer.rs` contains two variants:

- `SurfacePark { plugin, surface, display }`
- `WallpaperResample(DisplayId)`
