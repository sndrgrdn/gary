# Gary Ecosystem Architecture Plan (`garyd` + `gary-ui` + Native Clients)

## Overview

The Gary desktop ecosystem uses a single Cargo workspace (`/Users/sander/Developer/gary`) shipping a
tiny headless base daemon (`garyd`), shared Rust libraries (`garyd-core`, `gary-client`, `gary-ui`),
the zero-plugin `gary-shell` host with an empty `gary-widgets` registry, and a unified `gary` CLI.
`gary-wm` remains a separate standalone repository integrating loosely over the `garyd` bus.

The workspace intentionally ships zero built-in plugins or overlays today. `gary-widgets` exposes
an empty strict registry (`builtin_widgets()` returns `Vec::new()` with `BuiltinWidget::of::<P>()`
ready for one-line widget registration), and `gary-shell` preserves `run_live_shell_with_overlays`
as a clean extension hook for future overlays.

```text
                ┌────────────────────────────────────────────┐
                │            garyd  (tiny, headless)         │
                │  • Single CGEventTap (Hyper + Hotkeys +    │
                │    Media keys) : ONE Accessibility grant   │
                │  • Built-in keys.toml (Hyper + app switch) │
                │  • Live Theme store (preview/commit/revert)│
                │  • Unix-socket pub/sub + RPC bus           │
                │  • Display / inset registry                │
                └──────┬──────────┬──────────┬───────────────┘
                       │          │          │  $TMPDIR/gary/garyd.sock
            ┌──────────▼──┐ ┌─────▼────┐ ┌───▼───────────────┐
            │ gary-shell  │ │ gary-wm  │ │ future overlays   │
            │ bar host,   │ │ (separate│ │ and native        │
            │ plugin SDK  │ │  repo)   │ │ clients           │
            └─────────────┘ └──────────┘ └───────────────────┘
                     (all native UI clients share `gary-ui`)
```

## Locked Decisions

1. **Single Cargo workspace**: `garyd-core`, `gary-client`, `gary-ui`, `garyd`, `gary-plugin-sdk`,
   `gary-widgets`, `gary-shell`, and `gary` live in `/Users/sander/Developer/gary`. Future overlays
   or standalone native clients can attach via `gary-shell::run_live_shell_with_overlays` or the
   `garyd` bus.
2. **`keys.toml` owned by `garyd`**: Hyper key and declarative `app-shortcuts`
   (`hyper+return -> activate(com.superlogical.rex)`) run natively inside `garyd` with zero plugin
   overhead (< 100 us) and survive UI restarts.
3. **Connection-scoped safety**:
   - Client hotkey bindings use declarative replace (`SetHotkeys`) scoped to `ClientId`; disconnecting
     a client frees its hotkeys automatically.
   - Live theme previews use a connection-scoped transaction
     (`ThemeState::Committed | Previewing { owner, .. }`); disconnecting the preview owner before
     `ThemeCommit` automatically broadcasts `ThemeRevert`.
4. **`gary-wm` stays standalone**: keeps its own repository and standalone fallback; optionally
   connects to `garyd.sock` for live insets and live theme colors.
5. **Visual language**: Tinted Glass (`../gary-plugins/DESIGN.md`) encapsulated once in
   `crates/gary-ui`, shared by `gary-shell` and future native clients.

## Phases and Measurable Gates

### Phase 0: `garyd-core`, `gary-client`, and `garyd` Daemon
- Pure `#![forbid(unsafe_code)]` `crates/garyd-core` state machine (`DaemonCore`: client sessions,
  declarative `SetHotkeys`, built-in `keys.toml` shortcuts, `ThemeState` preview/commit/revert,
  topic pub/sub, `check_invariants()`, Tear PBT and Tear model).
- `crates/gary-client`: NDJSON Unix-socket client with reconnect and standalone `palette.toml`
  fallback.
- Headless `garyd` binary wiring `garyd-core` to `gary-macos` (`hyperkey`, `apps::activate_app`,
  global hotkey tap) and `gary-socket`.
- **Gate**: `scripts/check` and 500-run Tear model green; zero leaked hotkeys or stuck previews on
  random disconnects; `CGEventTap` to `garyd` to client round-trip < 150 us p95; built-in app
  switch < 100 us p95.

### Phase 1: Shared Tinted Glass Crate (`crates/gary-ui`)
- Pure Rust Rune UI kit: `GlassSurface`, `ListRow`, `Inset`, `SectionLabel`, `Hairline`, `Slider`,
  `Switch`, `ActionFooter`, `Kbd`, plus native `<text-input>`, 120Hz `<virtual-list>`, and cached
  `NSWorkspace` `<app-icon>` texture atlas.
- **Gate**: Headless Rune captures in dark and light themes with zero overflow warnings and verified
  `x=16` alignment; warm `<app-icon>` lookup < 50 us p95.

### Phase 2: Future Application Launcher (Deferred)
- Removed from the current zero-plugin workspace to keep the foundation minimal.
- Designed to attach either via `gary-shell::run_live_shell_with_overlays` or as a standalone
  `garyd` client built on `gary-ui`.
- Target gates when reintroduced: summon to first frame < 16 ms; keystroke-to-render < 2 ms p95;
  zero open/close animation (`@emil`).

### Phase 3: Future Theme Switcher (Deferred)
- Removed from the current zero-plugin workspace to keep the foundation minimal.
- Designed to drive `theme_preview()` and `theme_commit()` over `garyd` (with automatic revert on
  Esc or disconnect) once reintroduced.
- Target gate when reintroduced: preview round-trip < 8 ms; zero disk writes during preview.

### Phase 4: `gary-bar` Migration and Unified `gary` CLI
- Rename the desktop bar, popovers, and compiled-in plugin host to `gary-bar`, delegating Hyper
  key, global hotkeys, and live theme state to `garyd`.
- Keep `gary` as the unified CLI talking to `garyd`.
- **Gate**: Restarting `gary-bar` drops zero Hyper or hotkey events; full `scripts/check` and
  `just tear` green.
