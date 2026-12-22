# RFC index

`bin/rfcs --write` generates this file from the RFCs in `docs/rfcs/`. Edit the RFCs, then rerun it. Scan it for the statements that bind your change, and open an RFC for its reasoning.

| Block | Domain | Covers |
| --- | --- | --- |
| 00 | process | How Gary records, reviews, and checks architectural rules and domain language |
| 01 | runtime | Daemon, Shell, Theme, Displays, and the macOS translation boundary |
| 02 | plugins | Plugins, Menu Bar Items, Panels, OSDs, Gary Apps, and the plugin straitjacket |

## process

### [RFC-0001](0001-rfcs.md): Use RFCs for hard-to-reverse decisions and cross-codebase rules no tool can check

Status: enforced

- **0001.1** MUST: Use canonical vocabulary from `GLOSSARY.md` in new code, docs, and RFCs, and avoid terms listed under `_Avoid_`.
- **0001.2** MUST: Record a decision as an RFC only when it is hard to reverse, non-obvious without context, and resolves a real trade-off, or states a cross-codebase rule no linter or test can enforce.
- **0001.3** MUST: Run `bin/rfcs --write` and `bin/rfcs` before merging any RFC edit. Rules enforced by Cargo, Clippy, or Tear tests stay in code and are cited under `What checks this`.

## runtime

### [RFC-0101](0101-two-process-daemon-and-shell-split.md): Keep Gary split into one headless Daemon and one shared-GPU Shell

Status: enforced

- **0101.1** MUST: Keep Gary split into exactly two processes: the headless Daemon (`garyd`) for the Hyper Key, global Hotkeys, live Theme state, and Reserved Menu Bar Space, and one Shell (`gary`) rendering the Menu Bar, Panels, OSDs, and Gary Apps on one shared Metal and Rune context.
- **0101.2** MUST: Isolate all macOS-specific APIs and `unsafe` code inside `crates/gary-macos` behind `gary_types::Platform` and `PermissionsPort`.
- **0101.3** MUST NOT: Route Shell-only hardware Topics or mutations (Audio, Wi-Fi, Bluetooth, Brightness, Battery, Focus, Now Playing, and SF Symbols) through `garyd`. The Shell calls `gary-macos` directly via `Platform`, and runs blocking operations on background worker threads.

## plugins

### [RFC-0201](0201-compiled-in-plugin-straitjacket.md): Compile Plugins directly into Gary inside a strict Rust straitjacket

Status: enforced

- **0201.1** MUST: Compile Plugins directly into Gary inside `crates/gary-plugins` against `gary-plugin-sdk` (`GaryPlugin`), with zero runtime JS, TypeScript, Wasmtime, or external package-store host in the Shell.
- **0201.2** MUST: Keep every `GaryPlugin` pure, deterministic, and isolated from Rune and macOS. Use one exhaustive `step` transition, explicit `check_invariants` (defaulting to `Ok(())` for stateless Plugins), typed `Surface` and `Timer` keys, correlated `RequestId` async completions, and pure-data recursive `UiTree` lowered by `gary-shell::ui_lower`.
- **0201.3** MUST: Keep Menu Bar Items (with optional Panel), OSDs, and Gary Apps as distinct user presences within the Plugin ecosystem. A Menu Bar Item does not own an OSD, and keyboard-heavy Gary Apps use `gary-ui` and `garyd` rather than bloating `UiTree`.
- **0201.4** MUST NOT: Add proc-macro DSLs, manifest codegen pipelines, hand-written unit tests, or human review dossiers to the Plugin workflow. Verification stays compile-time lints (`crates/gary-plugins/clippy.toml`), Tear properties and models (`just tear-model <id>`), and direct visual inspection in the running Shell.
