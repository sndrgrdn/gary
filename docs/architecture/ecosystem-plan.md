# Gary Ecosystem Architecture Plan (`garyd` + `gary-ui` + Native Clients)

## Overview

The Gary desktop ecosystem uses a single Cargo workspace (`/Users/sander/Developer/gary`) shipping a tiny headless base daemon (`garyd`), shared Rust libraries (`garyd-core`, `gary-client`, `gary-ui`), and standalone native clients (`gary-bar`, `gary-launcher`, `gary-theme`), plus a unified `gary` CLI. `gary-wm` remains a separate standalone repository integrating loosely over the `garyd` bus.

```text
                ┌────────────────────────────────────────────┐
                │            garyd  (tiny, headless)         │
                │  • Single CGEventTap (Hyper + Hotkeys +    │
                │    Media keys) — ONE Accessibility grant   │
                │  • Built-in keys.toml (Hyper + app switch) │
                │  • Live Theme store (preview/commit/revert)│
                │  • Unix-socket pub/sub + RPC bus           │
                │  • Display / inset registry                │
                └──────┬──────────┬──────────┬──────────┬────┘
                       │          │          │          │  $TMPDIR/gary/garyd.sock
            ┌──────────▼──┐ ┌─────▼────┐ ┌───▼───────┐ ┌▼───────────┐
            │  gary-bar   │ │ gary-wm  │ │  gary-    │ │ gary-theme │
            │ bar, menus, │ │ (separate│ │  launcher │ │ switcher + │
            │ JS plugins  │ │  repo)   │ │  (Rune)   │ │  appliers  │
            └─────────────┘ └──────────┘ └───────────┘ └────────────┘
                     (all native UI clients share `gary-ui`)
```

## Locked Decisions

1. **Single Cargo workspace**: `garyd-core`, `gary-client`, `gary-ui`, `garyd`, `gary-bar`, `gary-launcher`, `gary-theme` live in `/Users/sander/Developer/gary`.
2. **`keys.toml` owned by `garyd`**: Hyper key and declarative `app-shortcuts` (`hyper+return -> activate(com.superlogical.rex)`) run natively inside `garyd` with zero JS VM overhead (< 100 µs) and survive UI restarts.
3. **Connection-scoped safety**:
   - Client hotkey bindings use declarative replace (`SetHotkeys`) scoped to `ClientId`; disconnecting a client frees its hotkeys automatically.
   - Live theme previews use a connection-scoped transaction (`ThemeState::Committed | Previewing { owner, .. }`); disconnecting the preview owner before `ThemeCommit` automatically broadcasts `ThemeRevert`.
4. **`gary-wm` stays standalone**: keeps its own repository and standalone fallback; optionally connects to `garyd.sock` for live insets and live theme colors.
5. **Visual language**: Tinted Glass (`../gary-plugins/DESIGN.md`) encapsulated once in `crates/gary-ui`, shared by `gary-bar`, `gary-launcher`, and `gary-theme`.

## Phases & Measurable Gates

### Phase 0 — `garyd-core` + `gary-client` + `garyd` Daemon
- Pure `#![forbid(unsafe_code)]` `crates/garyd-core` state machine (`DaemonCore`: client sessions, declarative `SetHotkeys`, built-in `keys.toml` shortcuts, `ThemeState` preview/commit/revert, topic pub/sub, `check_invariants()`, Tear PBT + Tear model).
- `crates/gary-client`: NDJSON Unix-socket client with reconnect and standalone `palette.toml` fallback.
- Headless `garyd` binary wiring `garyd-core` to `gary-macos` (`hyperkey`, `apps::activate_app`, global hotkey tap) and `gary-socket`.
- **Gate**: `scripts/check` + 500-run Tear model green; zero leaked hotkeys or stuck previews on random disconnects; `CGEventTap` → `garyd` → client round-trip < 150 µs p95; built-in app switch < 100 µs p95.

### Phase 1 — Shared Tinted Glass Crate (`crates/gary-ui`)
- Pure Rust Rune UI kit: `GlassSurface`, `ListRow`, `Inset`, `SectionLabel`, `Hairline`, `Slider`, `Switch`, `ActionFooter`, `Kbd`, plus native `<text-input>`, 120Hz `<virtual-list>`, and cached `NSWorkspace` `<app-icon>` texture atlas.
- **Gate**: Headless Rune captures in dark + light themes with zero overflow warnings and verified `x=16` alignment; warm `<app-icon>` lookup < 50 µs p95.

### Phase 2 — `gary-launcher` (Native Rust + Rune)
- Resident standalone client connecting to `garyd` (with standalone fallback).
- Pure Rust fuzzy frecency ranker, FSEvents app watcher + System Settings panes, native Rust calculator / unit / currency / timezone engine.
- Zero open/close animation (`@emil`), real native `<text-input>`, real macOS `.app` icons, 120Hz `<virtual-list>`.
- **Gate**: Summon to first frame < 16 ms; keystroke-to-render < 2 ms p95; `/break-ui` edge cases clean.

### Phase 3 — `gary-theme` (Native Rust + Rune)
- Resident standalone client connecting to `garyd`.
- Swatch picker driving `theme_preview()` on every arrow key (< 8 ms repaint across connected clients, zero disk writes) and `theme_commit()` + parallel external target sync (Ghostty, Helium, Neovim, macOS appearance) on Enter.
- **Gate**: Preview round-trip < 8 ms; automatic revert on Esc or crash.

### Phase 4 — `gary-bar` Migration & Unified `gary` CLI
- Rename desktop bar/popovers/JS-plugin host to `gary-bar`, delegating Hyper key, global hotkeys, and live theme state to `garyd`.
- Keep `gary` as the unified CLI talking to `garyd`.
- **Gate**: Restarting `gary-bar` drops zero Hyper/hotkey events; full `scripts/check` + `just tear` green.