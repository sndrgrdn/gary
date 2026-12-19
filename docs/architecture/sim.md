# Simulated macOS Host (`gary_core::sim`)

Behind the `sim` feature, `gary_core::sim::SimHost` executes
every `Effect` emitted by `Shell::step` in deterministic virtual time:

- `SimHost::drive(&mut shell, event)` stamps `(now, wall)`, removes a failed VM from `running_vms`
  on `VmFailed { vm, .. }`, runs `shell.step`, and applies every emitted `Effect` to in-memory
  mirrors: `armed_timers` (`BTreeMap<TimerId, Instant>`), `running_vms`
  (`BTreeMap<SlotKey, BTreeSet<VmId>>`), `mounted_surfaces`, `parked_surfaces`, `running_feeds`,
  `delivered_topics` (`Vec<(SlotKey, Topic, TopicPayload)>`), `menubar_hidden`, `dock_reserve`,
  `restore_persisted`, `bar_aside` (`BTreeMap<DisplayId, bool>`), `bar_contrast`,
  `click_monitor_active`, `ipc_replies`, and `exited: Option<ProcessExit>`.
- `SimHost::advance(&mut shell, delta)` delegates to `advance_bounded(shell, delta, 4_096)`.
- `SimHost::advance_bounded(&mut shell, delta, max_fires)` fires armed timers due within `delta` in
  `(deadline, TimerId)` order, advancing both `Instant` and `WallTime` deterministically to each
  deadline, then advances to the final target. It processes at most `max_fires` timer firings
  (guarding against self-rearming timers) and returns all emitted effects.
- Two runs with the same initial state and event/time script always produce bit-for-bit identical
  `Shell` state and effect histories.