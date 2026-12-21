# Gary Contributor Guide

This file is the engineering contract for Gary (`Gary.app`, `com.sndrgrdn.gary`), a programmable macOS
desktop shell built in Rust on [Rune](https://github.com/anomalyco/rune) and the Wasmtime Component
Model (`gary-wasm`). `README.md` and `docs/` describe user behaviour.

## Scope

Gary runs on macOS 27.3 and later on Apple Silicon. Plugins are Rust Wasm Component modules (`.wasm`)
built with `gary-plugin-sdk` against `wit/gary.wit` and hosted by `gary-wasm`. Do not author new
TypeScript/TSX/JS/JSX or PsychoScript plugin code.

The code, its Tear property tests (`tear-pbt`), and its Tear models (`crates/gary-tear`) are the
specification: each behaviour is stated by the test, property, or model beside it.

## Layout

Layers run downward. A crate depends only on crates below it.

| Crate | What it is | Platform |
|---|---|---|
| `crates/gary` | Single binary composition root (`MacosPlatform` -> `Arc<dyn Platform>`): CLI, `permissions`, `doctor`, `restore-after`, `supervise`, `app` (`#![forbid(unsafe_code)]`) | macOS 27 arm64 |
| `crates/gary-shell` | Rune host driver: multi-display bar, prewarmed VMs, zero-alloc symbol cache, timer scheduler, IPC bridge against `Platform` (`#![forbid(unsafe_code)]`) | pure Rust |
| `crates/gary-wasm` | Wasmtime Component Model host runtime, capability-gated WIT bindings, and `gary-ui` lowering (`#![forbid(unsafe_code)]`; headless PNG rasterization lives in `gary-shell::headless`) | pure Rust |
| `crates/gary-plugin-sdk` | Straitjacket Rust SDK for Wasm Component plugins (`wit/gary.wit`, `GaryPlugin`, `Effects`; `testing` behind `test-support`) | pure Rust / `wasm32-wasip2` |
| `crates/gary-script` | Legacy PsychoScript/TS VM runtime, pending removal; do not add new features (`#![forbid(unsafe_code)]`) | pure Rust |
| `crates/gary-caps` | Legacy PsychoScript/TS capability bindings, pending removal; do not add new features (`#![forbid(unsafe_code)]`) | pure Rust |
| `crates/gary-macos` | Sole macOS 27.3 Apple Silicon translation mapper implementing `Platform` + `PermissionsPort` (cached `OnceLock` SPI table, AppKit/SkyLight/TCC/Vision) | macOS 27 arm64 |
| `crates/gary-core` | Pure shell coordinator, `StateHub`, and explicit state machines (`M0..M7, M10..M11`), plus `sim::SimHost` | pure Rust |
| `crates/gary-socket` | The CLI Unix socket: `rustix` `poll` server and client | unix |
| `crates/gary-pkg` | Managed plugin package store (git, npm, local folder, atomic staging) | any |
| `crates/gary-protocol` | NDJSON IPC protocol, CLI command vocabulary, replay records, bounded `LineBuffer` | any |
| `crates/gary-config` | `manifest.json` (v2), `shell.json`, `theme.json`, `palette.toml`, package sources, paths | any |
| `crates/gary-types` | Newtypes, geometry, color/WCAG contrast, hotkeys, media/hyper keys, `RestartBudget`, time, `InvariantViolation` | any |

- Everything except `gary-macos` is `#![forbid(unsafe_code)]` (`gary-plugin-sdk` is
  `#![forbid(unsafe_code)]` on native builds and isolates `wit-bindgen` FFI shims strictly under
  `cfg(target_arch = "wasm32")`). Only `crates/gary` depends on
  `gary-macos`, injecting `Arc<dyn Platform>` downward. Every crate above `gary-macos` talks
  strictly to `gary_types::Platform` and `gary_types::PermissionsPort`.
- Native handles (`CGImage`, `AXUIElement`, `CFRunLoop`, Objective-C objects) stay in `gary-macos`.
- `docs/architecture/` documents the shell's design: modules, every state machine, events and effects,
  ports, the simulated macOS, wiring, and risks. Read it before changing `gary-core`, and update it in
  the same change.

## Explicit state machines

No implicit state machines. Any behaviour with modes or phases is an explicit state machine: root
lifecycle, plugin slot load/reload/restart, surface mounting and parking, builtin bar and contrast
resampling, menu-bar reveal, `StateHub` subscriptions and replay, system claims (menubar/dock/hyperkey),
input gates (hyper/media/hotkeys), config sync, onboarding/permissions, diagnostics/trace, and
supervisor supervision.

- **No encoded state.** Do not encode state in combinations of `bool`s, `Option`s, timestamps, counters,
  generation numbers, or ad-hoc flags.
- **Shape.**
  - One `enum State` whose variants carry only the data valid in that state.
  - One total transition function `step(&mut self, cx: &mut Cx<'_>, event: Event) -> Vec<Effect>` with
    an exhaustive `match` and no `_` arm over internal enums.
  - Effects are returned as data for the caller to run, never performed inside transitions.
  - Timers and asynchronous completions arrive as events carrying monotonic `Token` / `RequestId`s;
    stale fires are ignored by matching tokens rather than cancel flags.
- Document each machine in `docs/architecture/state-machines.md` and at its definition.

## Determinism

Every source of nondeterminism is an explicit input.

- No wall clock, monotonic clock, environment, randomness, thread, or sleep in pure crates
  (`clippy.toml` disallows the calls). Time arrives in `Input { now, wall, event }`.
- Never let `HashMap`/`HashSet` iteration order leak into behaviour or output: use `BTreeMap` /
  `BTreeSet`, or sort explicitly.
- Same inputs produce bit-for-bit identical outputs on every run and machine.

## Rust

- Edition 2024, pinned toolchain (`1.100.1`), default `rustfmt`. `just check` runs clippy with
  `-D warnings` under the workspace lints.
- **No panics outside tests.** No `unwrap`, `expect`, `panic!`, `unreachable!`, `todo!`, slice indexing,
  or checked-failure arithmetic on reachable input. Return `Option`/`Result` or make the case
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
   - Stateful and concurrent subsystems (`Shell`, `ShellDriver`, `PackageStore`, `gary-socket`, `PluginVm`, `@gary/files`) are verified by stateless/minimal-state Tear models checking real contracts and `check_invariants()`.
4. **`check_invariants`**. Every stateful type exposes `fn check_invariants(&self) -> Result<(), InvariantViolation>`.

Simulated platform support sits behind `sim` / `test-support` features and never compiles into default release builds.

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