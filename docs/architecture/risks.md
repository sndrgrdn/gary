# Phase 0 Verified Risks & Design Decisions

Verified empirically in `./tmp/phase0-spikes/verify` on macOS Apple Silicon (Rust 1.100.1,
`rune` and `rune-psychoscript` rev `a3ee6e60`, matching the pinned rev in `Cargo.toml`):

1. **`PollBudget` vs `time_limit` (`slice_ms`):** `time_limit` triggers a sticky fatal `Timeout`
   requiring `Script::reload`; use `PollBudget::callbacks(32).with_duration(3ms)` for cooperative
   120 Hz pacing and `time_limit(80-100ms)` as the runaway-loop watchdog.
2. **Notch bar requires `OverlaySpec` / `OverlayHandle`:** `OverlayPanel` bypasses AppKit menu-bar
   clamping (`ordinary = false`) and exposes `OverlayHandle::set_macos_level(isize)` for level
   26 <-> 23 transitions.
3. **Behind-window vibrancy uses `El::system_material` (`macos-backdrop`),** not `El::backdrop_blur`
   (which blurs in-window Rune content only).
4. **SF Symbols:** Rasterized in `gary-macos` via `NSImage::imageWithSystemSymbolName` -> RGBA ->
   `ImageCache::rgba` -> `El::pixels_fit` + `pixels_tint`, exposed to TSX as `<sf-symbol>`.
5. **Measured floor (15 VMs: 8 TSX widgets, 4 multi-surface panels, 3 headless services):**
   - Boot all 15 VMs: 6.11 ms; deduplicated memory: 0.89 MiB total.
   - Off-thread `precompile_module` p99: 0.20 ms; prewarmed main-thread swap p99: 0.13 ms.
   - 240 frames @ 120 Hz headless loop with 20 Hz live mutations: p50 = 0.001 ms, p99 = 0.004 ms.
   - 17/17 non-JSC private macOS symbols resolved cleanly via `dlsym`.
6. **Permanent local benchmark harness:** `crates/gary/benches/hot_paths.rs` is the hermetic
   hot-path benchmark and allocation harness. Run
   `cargo bench --offline -p gary --bench hot_paths -- --out tmp/perf-baseline/baseline.json` to
   record p50/p95/p99 latency, heap allocation count and bytes per operation, and peak RSS across
   `gary-core`, `gary-script`, `gary-caps`, `gary-shell`, `gary-protocol`, and `gary-socket` with
   no macOS desk-state side effects.