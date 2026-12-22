# Simulated host (`gary_core::sim`)

This reference documents `SimHost` from `crates/gary-core/src/sim.rs`.

Behind the `sim` feature, `SimHost` executes `Effect` values emitted by `Shell::step` in deterministic virtual time with no OS calls.

## Fields

`SimHost` exposes these public fields:

| Field | Type | Role |
| --- | --- | --- |
| `now` | `Instant` | Current virtual monotonic time (starts at `1_000 ms`). |
| `wall` | `WallTime` | Current virtual wall time (starts at `1_700_000_000_000_000 us`). |
| `armed_timers` | `BTreeMap<TimerId, Instant>` | Active timers mapped to their virtual deadline. |
| `mounted_surfaces` | `BTreeMap<(PluginId, SurfaceName, DisplayId), (SurfaceLayer, bool, Rect)>` | Currently mounted Surfaces with layer, focusable flag, and rectangle. |
| `parked_surfaces` | `BTreeSet<(PluginId, SurfaceName, DisplayId)>` | Currently parked Surfaces awaiting expiration or remount. |
| `running_feeds` | `BTreeSet<Topic>` | Topics currently started by `StartTopicFeed`. |
| `delivered_topics` | `Vec<(PluginId, Topic, TopicPayload)>` | Ordered log of every `DeliverTopic` effect applied. |
| `bar_aside` | `BTreeMap<DisplayId, bool>` | Latest `SetBarOverlayReveal` state per Display. |
| `bar_contrast` | `BTreeMap<DisplayId, Option<Rgba>>` | Latest `SetBarContrastForeground` color per Display. |
| `ipc_replies` | `BTreeMap<RequestId, Response>` | Replies recorded from `IpcReply`. |
| `exited` | `Option<ProcessExit>` | Exit code recorded from `Exit`. |

## Methods

`SimHost` provides these public methods:

- `SimHost::new() -> Self`: creates a fresh simulator with initial virtual clocks and empty maps. `Default` delegates to `new`.
- `SimHost::drive(&mut self, shell: &mut Shell, event: Event) -> Vec<Effect>`: stamps `self.now` and `self.wall`, calls `shell.step`, applies all emitted effects, and returns them.
- `SimHost::advance(&mut self, shell: &mut Shell, delta: Duration) -> Vec<Effect>`: calls `advance_bounded(shell, delta, 4_096)`.
- `SimHost::advance_bounded(&mut self, shell: &mut Shell, delta: Duration, max_fires: usize) -> Vec<Effect>`: fires armed timers due within `delta` in `(deadline, TimerId)` order, advances both `now` and `wall` to each deadline, then advances to the target time. Stops after `max_fires` timer firings and returns all emitted effects.
- `SimHost::apply_effects(&mut self, effects: &[Effect])`: updates `SimHost` mirrors for timer, Surface, Topic, Menu Bar, IPC, and exit effects. `RestoreAppFocus`, `SyncBuiltinBar`, `SampleWallpaperBand`, `SyncMediaKeys`, and `DispatchMediaKey` are no-ops in `SimHost`.

Two runs with the same initial state and event script produce identical `Shell` state and effect histories.
