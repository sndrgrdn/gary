# State machines of Gary (`gary-core`)

Every phased behaviour in `gary-core` is an explicit, total state machine checked by
`check_invariants(&self) -> Result<(), InvariantViolation>`.

| ID | Machine | Responsibility |
|---|---|---|
| M0 | `Shell` | Root lifecycle (`Booting`, `Running`, `Restarting`, `Quitting`), request routing, timer token tracking, cross-machine invariant gate |
| M1 | `PluginSlots` | Per-`(PluginId, PluginKind)` VM lifecycle (`Stopped`, `Running`, `Failed`, `Disabled`), keep-last-good hot reload, `RestartBudget(5, 60s)`, idle unload |
| M2 | `SurfaceManager` | Per-`(SlotKey, SurfaceName, DisplayId)` mount/park/unmount lifecycle, 60s park TTL, menu click-outside monitor, previous-app focus restore |
| M3 | `BarController` | Builtin 5-section notch-aware bar enablement (yields to custom `bar` plugin), clear-bar WCAG AAA 7:1 contrast tinting and wallpaper resample schedule |
| M4 | `MenuBarReveal` | Per-display `Normal` / `Aside` level-26-to-23 drop on top-edge hover, 100 ms pointer/native-bar poll timer |
| M5 | `StateHub` | Ref-counted topic subscriptions (start feed 0->1, stop + clear 1->0), change deduplication, global and scoped replay sessions |
| M6 | `SystemClaims` | Ref-counted menu-bar hide, stacked dock reservation + 1s reapply timer, hyperkey holds, crash-restore file persistence, isolated-mode guard |
| M7 | `InputGates` | `HyperGate` (200 ms tap vs hold, synthetic `"HYPR"` loop guard), `MediaGate` (symmetric down/up swallow), newest-wins hotkey table |
| M8 | `ConfigSync` | Debounced config/theme/palette/plugin FS reload, keep-last-valid on parse error, concurrent package install deduplication |
| M9 | `Onboarding` | Permission polling, first-launch / newly-missing summon gate, `grant-probe` re-entrancy guard, drag-tile 300s timeout |
| M10 | `Diagnostics` | 60s frame-timing ring (late if `duration > 1.5 * interval`), 100k trace ring (3s idle auto-off), 30s per-PID AX stall backoff |
| M11 | `Supervisor` | Child process supervision (`Idle`, `Running`, `BackingOff`, `Stopping`, `Exited`), exit codes 75/76, `RestartBudget(5, 60s)` |