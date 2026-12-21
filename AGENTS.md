# Gary Contributor Guide

Engineering contract for Gary (`Gary.app`, `com.sndrgrdn.gary`), a macOS 27.3+ Apple Silicon desktop shell in Rust on Rune with compiled-in `GaryPlugin`s. Keep this file evergreen: `Cargo.toml`, `crates/`, `Justfile`, and `clippy.toml` are truth for layout, crates, plugins, models, and tooling rules.

## Context pointers

- **Before changing any domain:** read its statements in `docs/rfcs/INDEX.md`; open an RFC only for its reasoning.
- **Before changing `gary-core`:** read `docs/architecture/` and update it in the same change.
- **When adding or changing a state machine:** document it in `docs/architecture/state-machines.md` and at its definition.

## Layering & scope

- `unsafe` and native macOS handles (`CGImage`, `AXUIElement`, `CFRunLoop`, Objective-C objects) live only in `crates/gary-macos`, opted in per module with `#![allow(unsafe_code)]`, a `// SAFETY:` comment, and immediate RAII wrapping.
- All other crates forbid `unsafe` and talk strictly to `Platform` and `PermissionsPort`. Only binary roots depend on `gary-macos` and inject `Arc<dyn Platform>` downward.

## Explicit state machines & determinism

- Model any behavior with modes or phases as one `enum State` carrying only the data valid in each variant. Do not encode state in `bool`s, `Option`s, timestamps, counters, or ad-hoc flags.
- Drive each machine with one total, exhaustive `step` returning effects as data (no `_` arms over internal enums, no side effects inside transitions).
- Correlate timers and async completions with monotonic `Token` or `RequestId` values; ignore stale fires by matching tokens rather than cancel flags.
- Expose `fn check_invariants(&self) -> Result<(), InvariantViolation>` on every stateful type.
- Keep nondeterminism explicit via inputs; never let `HashMap` or `HashSet` iteration order affect behavior or output (use `BTreeMap`/`BTreeSet` or sort explicitly).

## Rust & Metal rules

- **No panics outside tests:** avoid `unwrap`, `expect`, `panic!`, `unreachable!`, `todo!`, reachable slice indexing, and checked-failure arithmetic. Return `Option`/`Result`, or narrow `#[expect(clippy::expect_used, reason = "...")]` to the smallest scope when an invariant rules failure out.
- **Locks:** lift `.lock()`, `.read()`, and `.write()` into standalone `let` bindings outside `if let`, `while let`, and `match` headers. Drop heavy values and perform I/O outside locks.
- **Allocations & data:** deserialize directly without cloning `serde_json::Value`; skip `format!` on hot keys; freeze immutable tails to `Arc<str>` or `Box<[T]>`; compact with `Vec::retain`; use `Option<NonZeroU32>` where natural.
- **Metal:** never add persistent `.backdrop_blur()` on macOS Metal overlays (it flips `framebufferOnly = false` and pins AGX blit slabs; transient overlays only).

## Tear-only testing

- No `#[test]`, no `#[cfg(test)]` blocks, no example `tests/*.rs`, no golden snapshots, and no benchmarks.
- Automated tests are strictly Tear properties (`tear-pbt` in `[dev-dependencies]`) and Tear models (`tear-host` in `crates/gary-tear`) checking contracts and invariants.
- No `sleep`, `recv_timeout`, or wall-clock waits in tests or Tear models; drive sockets and state synchronously.
- Keep tests hermetic in tempdirs (never touch live sockets, `~/.config/gary`, or `~/Library/Logs/gary.log`). Gate live macOS tests on `#[ignore]` and `GARY_LIVE=1`; do not modify the running desktop session during unattended work.
- Keep simulated platform support behind `sim` and `test-support` features; never compile it into default release builds.

## Verification

- `just check` before reporting (`just check -p <crate>` while iterating on one crate).
- `just tear-model <id>` for each Tear model you changed.
- `just tear` for Tear properties and the full model suite.
- Build and run Gary live to verify UI and runtime changes.
