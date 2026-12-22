# Events and effects (`gary-core`)

This reference describes the transition contract and high-level categories for `gary_core::Shell::step`. For exact enum variants and fields, read `crates/gary-core/src/event.rs`, `crates/gary-core/src/effect.rs`, and `crates/gary-core/src/timer.rs`.

## Transition contract

`gary_core::Shell::step` is a total, deterministic transition function:

```text
Input { now: Instant, wall: WallTime, event: Event } -> Vec<Effect>
```

No file or network access, ambient clocks, randomness, Permission prompts, or OS handles enter `gary-core`.

## Input event categories

`Event` groups incoming state changes into these categories:

- Lifecycle events: startup, timer expiration, and shutdown requests.
- Topology and Theme updates: Display changes, configuration reloads, live Theme updates, and wallpaper band samples.
- Surface events (M2): show, hide, and click-outside notifications.
- Menu Bar reveal events (M4): top-edge hover and reveal sampling.
- Topic updates (M5): typed `TopicPayload` publications.
- Media Key events (M7): hardware key press, release, repeat, and modifiers.
- IPC requests: correlated `RequestId` commands entering from `gary-socket`.

## Emitted effect categories

`Effect` returns plain data for `gary-shell` or `gary_core::sim::SimHost` to execute:

- Timer commands: arm or cancel monotonic token-bearing timers (`TimerKind` covers Surface parking and wallpaper resampling).
- Surface lifecycle (M2): mount, park, unmount, and restore application focus.
- Menu Bar updates (M3 and M4): sync built-in Menu Bar layout, set WCAG contrast foreground color, sample wallpaper band, and move the Menu Bar aside during reveal.
- Topic delivery (M5): start and stop Topic subscriptions and deliver typed `TopicPayload` values to Plugins.
- Media Key routing (M7): sync claimed Media Keys and dispatch key events to active Plugins.
- IPC and exit: send correlated `IpcReply` payloads and request process exit.
