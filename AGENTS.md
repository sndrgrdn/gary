# Gary Contributor Guide

This file is the engineering contract for Gary (`Gary.app`, `com.sndrgrdn.gary`), a programmable macOS
desktop shell built in Rust on [Rune](https://github.com/anomalyco/rune) with compiled-in Rust
plugins (`gary-plugin-sdk` and `gary-plugins`). `README.md` and `docs/` describe user behaviour.

## Scope

Gary runs on macOS 27.3 and later on Apple Silicon. Plugins are compiled-in pure-Rust crates
implementing `GaryPlugin` from `gary-plugin-sdk` (built-in plugins live in `gary-plugins`), hosted
directly by `gary-shell` on Rune.

The code, its Tear property tests (`tear-pbt`), and its Tear models (`crates/gary-tear`) are the
specification: each behaviour is stated by the test, property, or model beside it.

Before changing code, read the statements of its domain in `docs/rfcs/INDEX.md`. Open an RFC only for its reasoning.

## Layout

Layers run downward. A crate depends only on crates below it.

| Crate | What it is | Platform |
|---|---|---|
| `crates/gary` | Single binary composition root (`MacosPlatform` to `Arc<dyn Platform>`): CLI (`plugin list`, `enable`, `disable` over `builtin_plugins()` and `shell.json`), `permissions`, `doctor`, `restore-after`, `supervise`, `app` (`#![forbid(unsafe_code)]`) | macOS 27 arm64 |
| `crates/garyd` | Headless Hyper key, global hotkey, and live theme bus daemon (`#![forbid(unsafe_code)]`) | macOS 27 arm64 |
| `crates/gary-shell` | Rune host driver: multi-display bar, compiled-in `GaryPlugin` hosting, `run_live_shell_with_overlays` hook, `src/ui_lower/` `UiTree` lowering, zero-alloc symbol cache, timer scheduler, IPC bridge, `headless` layout and CPU PNG rasterization against `Platform` (`#![forbid(unsafe_code)]`) | pure Rust |
| `crates/gary-plugins` | Empty strict built-in plugin registry (`builtin_plugins()` returns `Vec::new()`; `BuiltinPlugin::of::<P>()` ready for 1-line registration), enforced by strict crate-local `clippy.toml` (`#![forbid(unsafe_code)]`) | pure Rust |
| `crates/gary-plugin-sdk` | Pure-Rust straitjacket SDK for compiled-in plugins (`GaryPlugin::step`, typed `Surface` and `Timer` keys, correlated `RequestId` async effects, `UiTree` with `UiTree::validate()`, `DynPluginSlot`; `testing` with `tear-pbt` `fuzz_plugin` behind `test-support`; strict crate-local `clippy.toml`) (`#![forbid(unsafe_code)]`) | pure Rust |
| `crates/gary-ui` | Shared Tinted Glass Rune UI kit for native Rust clients (`#![forbid(unsafe_code)]`) | pure Rust |
| `crates/gary-macos` | Sole macOS 27.3 Apple Silicon translation mapper implementing `Platform` and `PermissionsPort` (cached `OnceLock` SPI table, AppKit/SkyLight/TCC/Vision) | macOS 27 arm64 |
| `crates/gary-core` | Pure shell coordinator, `StateHub`, and explicit state machines (`M0..M7, M10..M11`), plus `sim::SimHost` (`#![forbid(unsafe_code)]`) | pure Rust |
| `crates/garyd-core` | Pure deterministic state machine, `keys.toml` parser, and NDJSON wire protocol for `garyd` (`#![forbid(unsafe_code)]`) | pure Rust |
| `crates/gary-client` | Persistent NDJSON Unix-socket client for `garyd` with standalone `palette.toml` fallback (`#![forbid(unsafe_code)]`) | unix |
| `crates/gary-socket` | The CLI Unix socket: `rustix` `poll` server and client (`#![forbid(unsafe_code)]`) | unix |
| `crates/gary-protocol` | NDJSON IPC protocol, CLI command vocabulary, replay records, bounded `LineBuffer` (`#![forbid(unsafe_code)]`) | any |
| `crates/gary-config` | `manifest.json` (v2), `shell.json`, `theme.json`, `palette.toml`, paths (`#![forbid(unsafe_code)]`) | any |
| `crates/gary-types` | Newtypes, geometry, color/WCAG contrast, hotkeys, media/hyper keys, `RestartBudget`, time, `InvariantViolation` (`#![forbid(unsafe_code)]`) | any |

- Every crate except `gary-macos` is `#![forbid(unsafe_code)]`. Only `crates/gary` and `crates/garyd`
  depend on `gary-macos`; `crates/gary` injects `Arc<dyn Platform>` downward. Every crate above
  `gary-macos` talks strictly to `gary_types::Platform` and `gary_types::PermissionsPort`.
- Native handles (`CGImage`, `AXUIElement`, `CFRunLoop`, Objective-C objects) stay in `gary-macos`.
- `docs/architecture/` documents the shell design: modules, every state machine, events and effects,
  ports, the simulated macOS, wiring, and risks. Read it before changing `gary-core`, and update it in
  the same change.

## Explicit state machines

No implicit state machines. Any behaviour with modes or phases is an explicit state machine: root
lifecycle, plugin slot load/reload/restart, surface mounting and parking, builtin bar and contrast
resampling, menu-bar reveal, `StateHub` subscriptions and replay, system claims (menubar/dock/hyperkey),
input gates (hyper/media/hotkeys), config sync, diagnostics/trace, and supervisor supervision.

- **No encoded state.** Do not encode state in combinations of `bool`s, `Option`s, timestamps, counters,
  generation numbers, or ad-hoc flags.
- **Shape.**
  - One `enum State` whose variants carry only the data valid in that state.
  - One total transition function `step(&mut self, cx: &mut Cx<'_>, event: Event) -> Vec<Effect>` with
    an exhaustive `match` and no `_` arm over internal enums.
  - Effects are returned as data for the caller to run, never performed inside transitions.
  - Timers and asynchronous completions arrive as events carrying monotonic `Token` or `RequestId`
    values; stale fires are ignored by matching tokens rather than cancel flags.
- Document each machine in `docs/architecture/state-machines.md` and at its definition.

## Determinism

Every source of nondeterminism is an explicit input.

- No wall clock, monotonic clock, environment, randomness, thread, or sleep in pure crates
  (`clippy.toml` disallows the calls). Time arrives in `Input { now, wall, event }`.
- `gary-plugin-sdk` and `gary-plugins` enforce stricter crate-local `clippy.toml` rules that also
  ban hidden mutable state (`HashMap`, `HashSet`, `Cell`, `RefCell`, `UnsafeCell`, `Mutex`, `RwLock`,
  `OnceLock`, `LazyLock`, and atomics), panics, and wildcard enum matches.
- Never let `HashMap` or `HashSet` iteration order leak into behaviour or output: use `BTreeMap` or
  `BTreeSet`, or sort explicitly.
- Same inputs produce bit-for-bit identical outputs on every run and machine.

## Rust

- Edition 2024, pinned toolchain (`1.100.1`), default `rustfmt`. `just check` runs clippy with
  `-D warnings` under the workspace lints.
- **No panics outside tests.** No `unwrap`, `expect`, `panic!`, `unreachable!`, `todo!`, slice indexing,
  or checked-failure arithmetic on reachable input. Return `Option` or `Result` or make the case
  unrepresentable. Where an invariant truly rules failure out, use `#[expect(clippy::expect_used, reason = "...")]` on the smallest scope.
- Errors are enums implementing `std::error::Error` and `Display` by hand.
- `unsafe` lives in `gary-macos` only, opted in per module with `#![allow(unsafe_code)]`. Every block
  has a `// SAFETY:` comment and wraps raw handles in RAII types immediately.
- Keep visibility narrow (`pub(crate)` first). Public items have doc comments. Use `#[must_use]` on
  values that must not be dropped.
- Code shape: keep Rust files under 800 non-test lines (1,500 hard cap, 1,000 for test files;
  `scripts/file-size.sh`), and split into a module folder before approaching 800.
- Personal paths, hostnames, and credentials stay out of code, scripts, and fixtures.

## Testing

1. **Unit and integration tests** pin behaviour in each crate's `tests/` suite (or `#[cfg(test)]`).
2. **Tear property tests** (`tear-pbt`, `#[tear_pbt::test]` under `cargo test` / `nextest`):
   - One property per test, grounded in a documented contract, signature, or invariant.
   - Draw small, collision-rich domains plus hostile inputs; test both accept and reject directions.
   - `tear-pbt` stays strictly in `[dev-dependencies]` and never compiles into release builds.
3. **Tear model tests** (`tear-host` in `crates/gary-tear`, run via `just tear`):
   - Six models (`shell-surfaces`, `shell-deep`, `shell-boot`, `socket-race`, `daemon-core`, and
     `shell-driver` for native `GaryPlugin` plugins) verify stateful and concurrent subsystems against
     their contracts and `check_invariants()`.
4. **`check_invariants`**. Every stateful type exposes `fn check_invariants(&self) -> Result<(), InvariantViolation>`.

Simulated platform support sits behind `sim` and `test-support` features and never compiles into default release builds.

## Live-system safety

- The default test suite is 100% hermetic: every test takes paths as parameters and uses a temporary
  directory, never touching `$TMPDIR/gary.sock`, `$TMPDIR/garyd.sock`, `~/.config/gary`, or
  `~/Library/Logs/gary.log`. Live macOS tests are `#[ignore]`d and gated on `GARY_LIVE=1`.
- Do not modify the running desktop session during unattended tests or background work; live runs and
  verification on this Mac are fine when explicitly requested.

## Verification

`Justfile` is the single entry point for build, check, test, Tear, and Tart VM commands.

- Run `just check` before reporting (`just check -p <crate>` while owning one crate).
- Run `just tear` for nightly Tear properties and the 500-run model suite (`crates/gary-tear`).
