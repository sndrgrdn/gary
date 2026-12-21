# Gary

Gary (`Gary.app`, `com.sndrgrdn.gary`) is a macOS 27.3+ Apple Silicon desktop shell in Rust on Rune with compiled-in `GaryPlugin`s. [`docs/architecture/`](docs/architecture/) says why.

## Run it

- Build `build/Gary.app` with `scripts/bundle.sh --soak`.
- Install atomically over a live session: `ditto build/Gary.app ~/Applications/Gary.app.new`, run `codesign --verify --deep --strict ~/Applications/Gary.app.new`, stop with `~/.local/bin/gary login off`, swap with `mv`, re-run `codesign --verify --deep --strict ~/Applications/Gary.app`, and restart with `~/.local/bin/gary login on`.
- Inspect a running instance with `gary ping`, `gary plugin list`, `gary tree builtin.bar`, and `~/Library/Logs/gary.log`.

## Check it

- Iterate with `just check -p <crate>` and `just tear-model <id>`.
- Before committing, run `just fmt` and `just check` (fmt, `bin/rfcs`, file-size caps, `git diff --check`, no `#[test]`, clippy `--all-targets --all-features -D warnings`, shipped clippy `--lib --bins -D warnings`, and Tear PBTs via nextest).
- Run `just tear` for nightly Tear PBTs and the full 500-run `crates/gary-tear` model suite.
- Run `bin/rfcs --write` after editing an RFC to regenerate [`docs/rfcs/INDEX.md`](docs/rfcs/INDEX.md).

## Enforcing rules (inverse pyramid)

When a correction or new rule comes up, enforce it at the highest layer that works, in the same change:

1. Codebase shape: Rust types, explicit state machines, APIs, and crate boundaries
2. Static checks: workspace lints, crate-local `clippy.toml`, `scripts/check`, `bin/rfcs`, and `scripts/file-size.sh`, with error messages that name the fix
3. Verification: Tear properties (`#[tear_pbt::test]`), Tear models (`crates/gary-tear`), and running Gary live
4. Prose (`AGENTS.md`, RFCs, docs), only when nothing above can check it

Delete prose when a check replaces it. Never bend code to satisfy a linter: narrow or disable the rule with its reason next to it.

## Testing philosophy (Tear only)

- Application code, Tear properties (`#[tear_pbt::test]`, `tear-pbt` in `[dev-dependencies]`), and Tear models (`crates/gary-tear`) are the specification.
- Never write plain `#[test]`, example `tests/*.rs`, golden snapshots, or benchmarks (`scripts/check` rejects `#[test]`).
- Never use `sleep`, `recv_timeout`, or wall-clock waits in tests or Tear models; drive sockets, timers, and state synchronously.
- Keep default tests 100% hermetic in tempdirs (never touch `$TMPDIR/gary*.sock`, `~/.config/gary`, or `~/Library/Logs/gary.log`). Gate live macOS checks on `#[ignore]` and `GARY_LIVE=1`; do not modify the running desktop session during unattended work.
- Keep simulated platform support behind `sim` and `test-support` features; never compile it into release builds.
- Verify UI and runtime changes by building and running Gary live.

## Writing correct Rust in Gary

- **Layering & unsafe/FFI:** Put `#![forbid(unsafe_code)]` everywhere except `crates/gary-macos`, which opts in per module with `#![allow(unsafe_code)]` and a `// SAFETY:` comment. Keep native macOS handles (`CGImage`, `AXUIElement`, `CFRunLoop`, Objective-C objects) strictly in `gary-macos`; every crate above talks only to `Platform` and `PermissionsPort`, injected as `Arc<dyn Platform>` from binary roots. Inside `unsafe`/FFI, use strict provenance (`.addr()`, `.wrapping_byte_add()`, `without_provenance*`, `ptr::from_ref`, never `usize` round-trips), `&raw const`/`&raw mut` projections, `read_unaligned`, full-slice `.as_mut_ptr()`, `u8` FFI bool out-params, and immediate RAII handle wrappers (`OwnedFd`, retained ObjC/CF types).
- **Explicit state machines & determinism:** Model any behavior with modes or phases as one `enum State` carrying only the data valid in each variant; never encode state in `bool`s, `Option`s, timestamps, counters, or ad-hoc flags. Drive each machine with one total, exhaustive `step` returning effects as data (no `_` arms over internal enums, no side effects inside transitions). Correlate timers and async completions via monotonic `Token`/`RequestId` values and ignore stale fires rather than cancel flags. Expose `fn check_invariants(&self) -> Result<(), InvariantViolation>` on every stateful type. Keep nondeterminism explicit via inputs (`now`, `wall`, events) and never let `HashMap`/`HashSet` iteration order leak (use `BTreeMap`/`BTreeSet` or sort explicitly).
- **Panics, errors & API shape:** Do not panic outside tests (`unwrap`, `expect`, `panic!`, `unreachable!`, `todo!`, reachable slice indexing, checked-failure arithmetic). Return `Option`/`Result` or make failure unrepresentable, or narrow `#[expect(clippy::expect_used, reason = "...")]` to the smallest scope when an invariant rules failure out. Write errors as hand-written enums implementing `std::error::Error` and `Display`. Keep visibility narrow (`pub(crate)` first), doc-comment public items, mark drop-sensitive returns `#[must_use]`, and keep files under 800 non-test lines (split into a module folder before approaching it).
- **Compile & codegen:** Split `>= 15`-line generic `impl Into`/`AsRef` entrypoints into thin `#[inline]` shells calling non-generic inner functions. Erase chunked `<R: Read, W: Write>` engines to `&mut dyn Read`/`&mut dyn Write`. Outline cold slow/error paths with `#[cold] #[inline(never)]`. Put `#[track_caller]` on invariant and index helpers.
- **Layout & allocations:** Keep `Result<T, E>` small and hot enums compact by boxing cold payloads. Freeze immutable tails to `Box<str>`, `Box<[T]>`, `Arc<str>`, or `Arc<[T]>`. Reuse buffers via `clone_from` and `shrink_to`. Pack optional indices as `Option<NonZeroU32>`. Compact in-place with `Vec::retain`. Use lazy `_else` thunks.
- **Strings, Serde & loops:** Skip `format!` on lookup keys and hot render/frame paths (use tuples, `Display` adapters, cached keys, or single-pass `Cow<'_, str>` scans). Use ASCII fast paths while preserving Unicode parity. Stream `serde_json::to_writer`, deserialize directly with `T::deserialize(&val)` or typed structs without cloning `serde_json::Value`, and mark borrowed wire `Cow<'de, str>` fields `#[serde(borrow)]`. Narrow slices once before loops (`chunks_exact`). Drain `try_recv()` channels in bounded batches. Prefer `x * x` over `powi(2)`/`powf(2.0)` and `[u8; 256]` LUTs over byte ladders.
- **Locks & I/O:** Lift `.lock()`, `.read()`, and `.write()` into standalone `let` bindings outside `if let`, `while let`, and `match` headers (Rust extends header temporaries across the entire block or arms). Swap and `drop` heavy collections/handles and perform I/O or OS calls outside locks. Prefer OS `Mutex` plus RAII unwind guards over spinlocks. Check `#[must_use]` `flush()` results. Use `DirEntry::file_type()` and preserve `O_NOFOLLOW | O_NONBLOCK` symlink safety.
- **Metal & Rune overlays:** Never add persistent `.backdrop_blur()` on macOS Metal overlays (it flips `framebufferOnly = false` and pins AGX blit slabs; transient overlays only).

## Read the domain

- Before changing code, read its domain statements in [`docs/rfcs/INDEX.md`](docs/rfcs/INDEX.md). Open an RFC only for its reasoning.
- Name things with the words in [`GLOSSARY.md`](GLOSSARY.md).
- Before changing `gary-core` or adding/changing a state machine, read and update [`docs/architecture/`](docs/architecture/) (including [`docs/architecture/state-machines.md`](docs/architecture/state-machines.md)).
- [`docs/README.md`](docs/README.md) indexes the rest of the docs.
