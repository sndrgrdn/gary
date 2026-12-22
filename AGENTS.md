# Gary

Gary (`Gary.app`, `com.sndrgrdn.gary`) is a macOS 27.3+ Apple Silicon desktop shell in Rust on Rune with compiled-in `GaryPlugin` implementations.

## Read the domain first

- Before changing code, scan the statements that bind your area in [`docs/rfcs/INDEX.md`](docs/rfcs/INDEX.md). Open an RFC only when you need its reasoning.
- Before naming a type, module, command, or doc term, read [`GLOSSARY.md`](GLOSSARY.md). Avoid every `_Avoid_` term.
- Before changing `gary-core`, adding a state machine, or modifying a state machine, read and update [`docs/architecture/state-machines.md`](docs/architecture/state-machines.md) and the matching file under [`docs/architecture/`](docs/architecture/).
- Before writing or reviewing user docs, read [`docs/README.md`](docs/README.md).
- Before changing UI, Theme tokens, or Rune views, read [`DESIGN.md`](DESIGN.md).

## Build and run

- Build `build/Gary.app` with `just bundle` (default `--soak`).
- Build, verify the signature, install atomically to `~/Applications/Gary.app`, and restart with `just deploy`.
- Inspect a running instance with `gary ping`, `gary plugin list`, `gary tree builtin.bar`, and `~/Library/Logs/gary.log`.

## Check before committing

- Iterate on one crate with `just check -p <crate>`.
- Iterate on one Tear model with `just tear-model <id>`.
- Before committing, run `just fmt` and `just check`. `scripts/check` checks formatting, `bin/rfcs`, file-size caps, `git diff --check`, no `#[test]`, Clippy `--all-targets --all-features -D warnings`, shipped Clippy `--lib --bins -D warnings`, and Tear property tests through nextest.
- Run `just tear` for nightly Tear property tests and the full `crates/gary-tear` model suite.
- After editing an RFC, run `bin/rfcs --write` to regenerate [`docs/rfcs/INDEX.md`](docs/rfcs/INDEX.md).

## Enforce rules at the highest layer

When a correction or new rule comes up, enforce it at the highest layer that works, in the same change:

1. Codebase shape: Rust types, explicit state machines, APIs, and crate boundaries.
2. Static checks: workspace lints, crate-local `clippy.toml`, `scripts/check`, `bin/rfcs`, and `scripts/file-size.sh`, with error messages that name the fix.
3. Verification: Tear properties (`#[tear_pbt::test]`), Tear models (`crates/gary-tear`), and running Gary live.
4. Prose (`AGENTS.md`, RFCs, and docs), only when no layer above can check it.

Delete prose when a check replaces it. Do not bend code to satisfy a linter. Narrow or disable the rule with its reason next to it.

## Testing policy (Tear only)

- Application code, Tear properties (`#[tear_pbt::test]`, `tear-pbt` in `[dev-dependencies]`), and Tear models (`crates/gary-tear`) are the specification.
- Never write plain `#[test]`, example `tests/*.rs`, golden snapshots, or benchmarks. `scripts/check` rejects `#[test]`.
- Never use `sleep`, `recv_timeout`, or wall-clock waits in tests or Tear models. Drive sockets, timers, and state synchronously.
- Keep default tests hermetic in tempdirs. Never touch `$TMPDIR/gary*.sock`, `~/.config/gary`, or `~/Library/Logs/gary.log`.
- Gate live macOS checks on `#[ignore]` and `GARY_LIVE=1`. Do not modify the running desktop session during unattended work.
- Keep simulated platform support behind `sim` and `test-support` Cargo flags. Never compile it into release builds.
- Verify UI and runtime changes by building and running Gary live.

## Rust rules

### Layering, `unsafe`, and FFI

- Put `#![forbid(unsafe_code)]` in every crate except `crates/gary-macos`. Opt in per module with `#![allow(unsafe_code)]` and a `// SAFETY:` comment.
- Keep native macOS handles (`CGImage`, `AXUIElement`, `CFRunLoop`, Objective-C objects) inside `gary-macos`. Every crate above talks only to `Platform` and `PermissionsPort`, injected as `Arc<dyn Platform>` from binary roots.
- Inside `unsafe` and FFI code, use strict provenance (`.addr()`, `.wrapping_byte_add()`, `without_provenance*`, and `ptr::from_ref`, never `usize` round-trips).
- Use `&raw const` and `&raw mut` projections, `read_unaligned`, full-slice `.as_mut_ptr()`, `u8` FFI bool out-parameters, and immediate RAII handle wrappers (`OwnedFd`, retained ObjC or CF types).

### State machines and determinism

- Model any behavior with modes or phases as one `enum State` carrying only the data valid in each variant. Never encode state in `bool` flags, `Option` fields, timestamps, counters, or ad-hoc flags.
- Drive each machine with one total, exhaustive `step` returning effects as data. Do not write `_` arms over internal enums or perform side effects inside transitions.
- Correlate timers and async completions with monotonic `Token` or `RequestId` values. Ignore stale fires instead of using cancel flags.
- Expose `fn check_invariants(&self) -> Result<(), InvariantViolation>` on every stateful type.
- Keep nondeterminism explicit through inputs (`now`, `wall`, and events). Never let `HashMap` or `HashSet` iteration order leak. Use `BTreeMap`, `BTreeSet`, or explicit sorting.

### Panics, errors, and API shape

- Do not panic outside tests. Avoid `unwrap`, `expect`, `panic!`, `unreachable!`, `todo!`, reachable slice indexing, and checked-failure arithmetic.
- Return `Option` or `Result`, or make failure unrepresentable. When an invariant rules failure out, narrow `#[expect(clippy::expect_used, reason = "...")]` to the smallest scope.
- Write errors as hand-written enums implementing `std::error::Error` and `Display`.
- Keep visibility narrow (`pub(crate)` first). Doc-comment public items. Mark drop-sensitive returns `#[must_use]`.
- Keep files under 800 non-test lines. Split into a module folder before approaching the limit.

### Compile time and codegen

- Split generic `impl Into` or `impl AsRef` entrypoints of 15 lines or longer into thin `#[inline]` shells calling non-generic inner functions.
- Erase chunked `<R: Read, W: Write>` engines to `&mut dyn Read` and `&mut dyn Write`.
- Outline cold slow or error paths with `#[cold] #[inline(never)]`.
- Put `#[track_caller]` on invariant and index helpers.

### Layout and allocations

- Keep `Result<T, E>` small and hot enums compact by boxing cold payloads.
- Freeze immutable tails to `Box<str>`, `Box<[T]>`, `Arc<str>`, or `Arc<[T]>`.
- Reuse buffers with `clone_from` and `shrink_to`.
- Pack optional indices as `Option<NonZeroU32>`.
- Compact in place with `Vec::retain`. Use lazy `_else` thunks.

### Strings, Serde, and loops

- Skip `format!` on lookup keys and hot render or frame paths. Use tuples, `Display` adapters, cached keys, or single-pass `Cow<'_, str>` scans.
- Use ASCII fast paths while preserving Unicode parity.
- Stream with `serde_json::to_writer`. Deserialize directly with `T::deserialize(&val)` or typed structs without cloning `serde_json::Value`. Mark borrowed wire `Cow<'de, str>` fields `#[serde(borrow)]`.
- Narrow slices once before loops with `chunks_exact`. Drain `try_recv()` channels in bounded batches.
- Prefer `x * x` over `powi(2)` or `powf(2.0)`. Prefer `[u8; 256]` lookup tables over byte ladders.

### Locks and file operations

- Lift `.lock()`, `.read()`, and `.write()` into standalone `let` bindings outside `if let`, `while let`, and `match` headers. Rust extends header temporaries across the entire block or arms.
- Swap and `drop` heavy collections or handles and run file, socket, or OS calls outside locks.
- Prefer OS `Mutex` plus RAII unwind guards over spinlocks.
- Check `#[must_use]` `flush()` results.
- Use `DirEntry::file_type()` and preserve `O_NOFOLLOW | O_NONBLOCK` symlink safety.

### Metal and Rune Surfaces

- Never add persistent `.backdrop_blur()` on macOS Metal Surfaces. It flips `framebufferOnly = false` and pins AGX blit slabs. Use it only on transient Surfaces.
