# Architecture overview

This explanation describes the key design choices behind Gary. It covers the two-process split, compiled-in Plugins, macOS isolation, Rune system materials, and Tear verification.

For exact crate tables, enums, and trait methods, see [Modules](modules.md), [Events and effects](events.md), [State machines](state-machines.md), [Ports and Permissions](ports.md), and [Host wiring](wiring.md).

## Two-process split

Gary runs as two processes per [RFC-0101](../rfcs/0101-two-process-daemon-and-shell-split.md):

- The Daemon (`garyd`) runs headless and owns the Hyper Key, global Hotkeys, Reserved Menu Bar Space, and live Theme state. Those invariants survive Shell restarts.
- The Shell (`gary`) owns one shared Metal and Rune GPU context that renders the Menu Bar, Panels, OSDs, and both Gary Apps (`gary-launcher` and `gary-theme`).

Running one GPU process avoids duplicating Metal devices, shader pipelines, font atlases, and AppKit stacks across separate UI apps. Keeping Shell-only hardware Topics out of `garyd` prevents the tiny Daemon from becoming a serialized IPC bottleneck.

## Compiled-in Plugins in a Rust straitjacket

Per [RFC-0201](../rfcs/0201-compiled-in-plugin-straitjacket.md), all 12 Plugins live inside `crates/gary-plugins` and compile directly against `gary-plugin-sdk`. Gary carries no JavaScript runtime, TypeScript host, or WebAssembly engine.

Each `GaryPlugin` is pure and deterministic:

- State changes happen through one exhaustive `step` transition that returns effects as data.
- Stateful Plugins expose `check_invariants` to catch invalid states immediately.
- Asynchronous completions correlate with monotonic `RequestId` values, so stale results are ignored safely.
- User interfaces return a recursive `UiTree` value lowered by `gary-shell::ui_lower`.
- `PluginPresence` enforces at compile time that a Menu Bar Item never owns an OSD.

Crate-local `clippy.toml` rules enforce `#![forbid(unsafe_code)]`, block ambient clocks and filesystem access, and ban wildcards and panics. You get strong isolation guarantees using standard Rust types rather than a runtime sandbox.

## Single macOS translation boundary

Every crate except `gary-macos` forbids `unsafe` code. Only `gary` and `garyd` depend on `gary-macos`. The composition roots construct `MacosPlatform` once and pass `Arc<dyn Platform>` downward.

When Apple changes a macOS 27 API or private interface, only `crates/gary-macos` needs an edit. Above that boundary, every crate runs identically against `FakePlatform` in hermetic tests. Permissions live in a separate flat `PermissionsPort` trait with four app-level grants (`accessibility`, `automation`, `bluetooth`, and `location`), keeping privacy prompts out of Plugin manifests and `gary-core`.

## Rune Surface layering and materials

On macOS 27.3, Gary builds its Menu Bar and Panel Surfaces with Rune's `OverlaySpec` and adjusts stacking dynamically through `OverlayHandle::set_macos_level`:

- Normally the Menu Bar sits at level `26` (`SurfaceLayer::Notch`), above the System Menu Bar.
- When you hover the top edge to reveal the System Menu Bar, M4 (`MenuBarReveal`) lowers Gary's Menu Bar to level `23` and restores level `26` when the pointer leaves.
- **Theme Picker** renders at level `25` (`SurfaceLayer::Notch - 1`), and **Launcher** renders at level `27` (`SurfaceLayer::Notch + 1`).

For frosted backgrounds, `gary-ui` wraps Tinted Glass Surfaces in `El::system_material` (`SystemMaterial::Popover` or `SystemMaterial::Glass`) instead of persistent `El::backdrop_blur`. Persistent backdrop blur sets `framebufferOnly = false` on Metal render targets and pins extra GPU blit memory. Placing the outer elevation shadow on a non-material wrapper lets Rune render shadows cleanly alongside native macOS material.

## Deterministic verification with Tear

Gary uses Tear exclusively for automated verification. Plain `#[test]` unit tests are rejected by `scripts/check`.

- Pure crates run property-based tests (`#[tear_pbt::test]`) that generate sequences of events and assert state invariants after every step.
- `crates/gary-tear` hosts 20 state-machine models that run synchronously with zero `sleep` calls or wall-clock waits.
- `SimHost` executes every `Effect` emitted by `gary-core::Shell::step` in virtual time, making failures reproducible bit for bit.

Because live desktop rendering and macOS APIs still need real-world checks, contributors verify UI and runtime changes by running Gary live or inside the isolated Tart VM.
