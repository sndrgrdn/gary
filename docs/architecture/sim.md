# Simulated host (`gary_core::sim`)

This reference describes `SimHost`, Gary's deterministic virtual-time host for `gary-core`. For exact public fields, default values, and helper methods, read `crates/gary-core/src/sim.rs`.

Behind the `sim` Cargo feature, `SimHost` executes `Effect` values emitted by `Shell::step` in memory with no OS calls.

## Contract

`SimHost` maintains virtual monotonic and wall clocks alongside in-memory mirrors for armed timers, mounted and parked Surfaces, active Topics, delivered payloads, Menu Bar reveal and contrast state, IPC replies, and process exit status.

It exposes these methods:

- `SimHost::new`: constructs a simulator with deterministic initial clocks and empty state (`Default` delegates to `new`).
- `SimHost::drive`: stamps the current virtual clocks, runs `Shell::step`, applies every emitted `Effect`, and returns the emitted list.
- `SimHost::advance`: runs `advance_bounded` with the default firing cap.
- `SimHost::advance_bounded`: fires due timers in `(deadline, TimerId)` order, advances both virtual clocks to each deadline, then advances to the target time, stopping at `max_fires`.
- `SimHost::apply_effects`: applies emitted effects to the in-memory mirrors.

Two runs with the same initial state and event script produce bit-for-bit identical `Shell` state and effect histories.
