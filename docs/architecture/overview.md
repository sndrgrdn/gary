# Architecture overview

This explanation describes the key design choices behind Gary. It covers the two-process split, compiled-in Plugins, macOS isolation, Rune system materials, and Tear verification.

For crate tables, state machines, and wiring details, see [Modules](modules.md), [Events and effects](events.md), [State machines](state-machines.md), [Ports and Permissions](ports.md), and [Host wiring](wiring.md).

## Two-process split

Gary runs as a Daemon and a Shell per [RFC-0101](../rfcs/0101-two-process-daemon-and-shell-split.md):

- The Daemon (`garyd`) runs headless and owns the Hyper Key, global Hotkeys, Reserved Menu Bar Space, and live Theme state. Those invariants survive Shell restarts.
- The Shell (`gary`) owns one shared Metal and Rune GPU context that renders the Menu Bar, Panels, OSDs, and Gary Apps (`gary-launcher`, `gary-theme`, `gary-equalizer`, and `gary-camera`).

Running one GPU process avoids duplicating Metal devices, shader pipelines, font atlases, and AppKit stacks across separate UI apps. Keeping Shell-only hardware Topics out of `garyd` prevents the small Daemon from becoming a serialized IPC bottleneck.

## Compiled-in Plugins in a Rust straitjacket

Per [RFC-0201](../rfcs/0201-compiled-in-plugin-straitjacket.md), compiled-in Plugins live inside `crates/gary-plugins` and compile directly against `gary-plugin-sdk`. Gary carries no JavaScript runtime, TypeScript host, or WebAssembly engine.

Each `GaryPlugin` is pure and deterministic:

- State changes happen through one exhaustive `step` transition that returns effects as data.
- Stateful Plugins expose `check_invariants` to catch invalid states immediately.
- Asynchronous completions correlate with monotonic `RequestId` values, so stale results are ignored safely.
- User interfaces return a recursive `UiTree` value lowered by `gary-shell::ui_lower`.
- `PluginPresence` enforces at compile time that a Menu Bar Item never owns an OSD.

Crate-local `clippy.toml` rules enforce `#![forbid(unsafe_code)]`, block ambient clocks and filesystem access, and ban wildcards and panics. You get strong isolation guarantees using standard Rust types rather than a runtime sandbox.

## Single macOS translation boundary

Every crate except `gary-macos` forbids `unsafe` code. Only `gary` and `garyd` depend on `gary-macos`. The composition roots construct `MacosPlatform` once and pass `Arc<dyn Platform>` downward.

When Apple changes a macOS 27 API or private interface, only `crates/gary-macos` needs an edit. Above that boundary, every crate runs identically against `FakePlatform` in hermetic tests. Permissions live in a separate flat `PermissionsPort` trait, keeping privacy prompts out of Plugin manifests and `gary-core`.

## Rune Surface layering and materials

On macOS 27.3, Gary builds its Menu Bar and Panel Surfaces with Rune's `OverlaySpec` and adjusts stacking dynamically through `OverlayHandle::set_macos_level`:

- Normally the Menu Bar sits above the System Menu Bar (`SurfaceLayer::Notch`).
- When you hover the top edge to reveal the System Menu Bar, M4 (`MenuBarReveal`) lowers Gary's Menu Bar below it and restores stacking when the pointer leaves.
- **Theme Picker** renders just below the Menu Bar, **Equalizer** and **Camera** render at the Panel and OSD level, and **Launcher** renders just above the Menu Bar.

For frosted backgrounds, `gary-ui` wraps Tinted Glass Surfaces in `El::system_material` (`SystemMaterial::Popover` or `SystemMaterial::Glass`), and the glassy Menu Bar uses `SystemMaterial::Backdrop` (`CABackdropLayer`, falling back to `UnderWindowBackground`) instead of persistent `El::backdrop_blur`. Persistent backdrop blur sets `framebufferOnly = false` on Metal render targets and pins extra GPU blit memory. Placing the outer elevation shadow on a non-material wrapper lets Rune render shadows cleanly alongside native macOS material.

## Deterministic verification with Tear

Gary uses Tear exclusively for automated verification. Plain `#[test]` unit tests are rejected by `scripts/check`.

- Pure crates run property-based tests (`#[tear_pbt::test]`) that generate sequences of events and assert state invariants after every step.
- `crates/gary-tear` hosts state-machine models that run synchronously with zero `sleep` calls or wall-clock waits.
- `SimHost` executes every `Effect` emitted by `gary-core::Shell::step` in virtual time, making failures reproducible bit for bit.

Because live desktop rendering and macOS APIs still need real-world checks, contributors verify UI and runtime changes by running Gary live or inside the isolated Tart VM.
