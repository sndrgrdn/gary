---
id: RFC-0201
title: Compile Plugins directly into Gary inside a strict Rust straitjacket
domain: plugins
status: enforced
---

# Compile Plugins directly into Gary inside a strict Rust straitjacket

## Statements

- **0201.1** MUST: Compile Plugins directly into Gary inside `crates/gary-plugins` against `gary-plugin-sdk` (`GaryPlugin`), with zero runtime JS, TypeScript, Wasmtime, or external package-store host in the Shell.
- **0201.2** MUST: Keep every `GaryPlugin` pure, deterministic, and isolated from Rune and macOS. Use one exhaustive `step` transition, explicit `check_invariants` (defaulting to `Ok(())` for stateless Plugins), typed `Surface` and `Timer` keys, correlated `RequestId` async completions, and pure-data recursive `UiTree` lowered by `gary-shell::ui_lower`.
- **0201.3** MUST: Keep Menu Bar Items (with optional Panel), OSDs, and Gary Apps as distinct user presences within the Plugin ecosystem. A Menu Bar Item does not own an OSD, and keyboard-heavy Gary Apps use `gary-ui` and `garyd` rather than bloating `UiTree`.
- **0201.4** MUST NOT: Add proc-macro DSLs, manifest codegen pipelines, hand-written unit tests, or human review dossiers to the Plugin workflow. Verification stays compile-time lints (`crates/gary-plugins/clippy.toml`), Tear properties and models (`just tear-model <id>`), and direct visual inspection in the running Shell.

## Rationale

Gary's Plugins are first-party desktop components written under tight compile-time constraints and verified directly by running Gary. Hosting them directly in Rust deletes about 39k net lines of TypeScript, Wasm, package-store, and legacy app code. It also removes the `allow-unsigned-executable-memory` entitlement, preserves strict isolation through Rust types and crate-local Clippy lints, and keeps a clean boundary if external Plugins are ever needed later.

## Considered options

- **Wasmtime and WIT Component Model** (rejected). Imposed about 18.8k lines of duplication and `allow-unsigned-executable-memory` only to host first-party system components. It remains a reversible option behind `GaryPlugin` if external Plugins are ever needed.
- **TypeScript, PsychoScript, or Luau** (rejected). Weaker typing, hidden mutable state, and poorer exhaustiveness guarantees than compiled Rust.
- **Custom proc-macro DSL, codegen, and verification dossiers** (rejected). Unnecessary complexity. Humans verify by running Gary and inspecting the finished UI.

## What checks this

- `crates/gary-plugins/clippy.toml` and `crates/gary-plugin-sdk/clippy.toml` (`#![forbid(unsafe_code)]`, banned panics, wildcards, hidden mutable state, clocks, env, fs, and threads).
- `gary_plugin_sdk::PluginPresence` enforces `RFC-0201.3` at compile time (`MenuBarItem`, `MenuBarItemWithPanel`, or `Osd`, never combining Menu Bar Item and OSD).
- `scripts/check` and `just tear`.
