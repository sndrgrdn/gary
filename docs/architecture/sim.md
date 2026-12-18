# Simulated macOS Host (`gary_core::sim`)

Behind the `sim` feature (automatically enabled by `hegel`), `gary_core::sim::SimHost` executes
every `Effect` emitted by `Shell::step` in deterministic virtual time:

- `SimHost::drive(&mut shell, event)` stamps `(now, wall)`, runs `shell.step`, and applies every
  emitted `Effect` to in-memory mirrors (`running_vms`, `mounted_surfaces`, `parked_surfaces`,
  `running_feeds`, `menubar_hidden`, `dock_reserve`, `bar_levels`, `bar_contrast`, `ipc_replies`).
- `SimHost::advance(&mut shell, delta)` fires armed timers in `(deadline, TimerId)` order, advancing
  both `Instant` and `WallTime` deterministically without touching the OS clock.
- Two runs with the same initial state and event/time script always produce bit-for-bit identical
  `Shell` state and effect histories.