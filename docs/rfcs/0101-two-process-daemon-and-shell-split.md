---
id: RFC-0101
title: Keep Gary split into one headless Daemon and one shared-GPU Shell
domain: runtime
status: enforced
---

# Keep Gary split into one headless Daemon and one shared-GPU Shell

## Statements

- **0101.1** MUST: Keep Gary split into exactly two processes: the headless Daemon (`garyd`) for the Hyper Key, global Hotkeys, live Theme state, and Reserved Menu Bar Space, and one Shell (`gary`) rendering the Menu Bar, Panels, OSDs, and Gary Apps on one shared Metal and Rune context.
- **0101.2** MUST: Isolate all macOS-specific APIs and `unsafe` code inside `crates/gary-macos` behind `gary_types::Platform` and `PermissionsPort`.
- **0101.3** MUST NOT: Route Shell-only hardware Topics or mutations (Audio, Wi-Fi, Bluetooth, Brightness, Battery, Focus, Now Playing, and SF Symbols) through `garyd`. The Shell calls `gary-macos` directly via `Platform`, and runs blocking operations on background worker threads.

## Rationale

Each separate Rune and Metal UI process allocates its own GPU device, shader pipelines, font atlas, and AppKit stack (roughly 15 to 25 MB baseline each). Keeping all UI inside one Shell shares that cost while `garyd` keeps the Hyper Key, Hotkeys, and Theme alive across Shell restarts. Calling hardware APIs directly from the Shell prevents `garyd` from becoming a serialized IPC bottleneck.

## Considered options

- **Process per UI app (gary-bar, gary-launcher, gary-theme)** (rejected). Multiplies Metal and Rune baseline memory across every UI process and duplicates IPC plumbing.
- **God-daemon owning every macOS hardware call** (rejected). Serializes high-frequency snapshots and icon rasterization over a Unix socket and turns the small Hotkey Daemon into a bottleneck.

## What checks this

- `#![forbid(unsafe_code)]` on every crate except `crates/gary-macos`.
- `crates/gary/Cargo.toml` and `crates/garyd/Cargo.toml` are the only crates depending on `gary-macos`.
