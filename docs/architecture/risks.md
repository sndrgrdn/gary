# Phase 0 Verified Risks & Design Decisions

Verified empirically in `./tmp/phase0-spikes/verify` on macOS Apple Silicon (Rust 1.100.1,
`rune` rev `a3ee6e60`, matching the pinned rev in `Cargo.toml`):

1. **Notch bar requires `OverlaySpec` / `OverlayHandle`:** `OverlayPanel` bypasses AppKit menu-bar
   clamping (`ordinary = false`) and exposes `OverlayHandle::set_macos_level(isize)` for level
   26 <-> 23 transitions.
2. **Behind-window vibrancy uses `El::system_material` (`macos-backdrop`),** not `El::backdrop_blur`
   (which blurs in-window Rune content only).
3. **SF Symbols:** Rasterized in `gary-macos` via `NSImage::imageWithSystemSymbolName` -> RGBA ->
   `ImageCache::rgba` -> `El::pixels_fit` + `pixels_tint`, exposed to plugins via `Icon` and
   `UiNode::Symbol` in `gary-plugin-sdk` and lowered in `gary-shell::ui_lower`.
4. **Measured floor:**
   - 240 frames at 120 Hz headless loop with 20 Hz live mutations: p50 = 0.001 ms, p99 = 0.004 ms.
   - 17/17 non-JSC private macOS symbols resolved cleanly via `dlsym`.
5. **Permanent local benchmark harness:** `crates/gary/benches/hot_paths.rs` is the hermetic
   hot-path benchmark and allocation harness. Run
   `cargo bench --offline -p gary --bench hot_paths -- --out tmp/perf-baseline/baseline.json` to
   record p50/p95/p99 latency, heap allocation count and bytes per operation, and peak RSS across
   `gary-core`, `gary-shell`, `gary-protocol`, and `gary-socket` with no macOS desk-state side
   effects.
