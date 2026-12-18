# State machines of Gary (`gary-core`)

Every phased behaviour in `gary-core` is an explicit, total state machine checked by
`check_invariants(&self) -> Result<(), InvariantViolation>`. Permissions are intentionally outside
`gary-core` in their own dedicated flat `PermissionsPort` layer, completely decoupled from plugin
manifests and capability catalogs.

| ID | Machine | Responsibility |
|---|---|---|
| M0 | `Shell` | Root lifecycle (`Booting`, `Running`, `ShuttingDown`), single source of truth for config/theme/catalog, request routing, cross-machine invariant gate |
| M1 | `PluginSlots` | Per-`(PluginId, PluginKind)` VM lifecycle (`Stopped`, `Loading`, `Running`, `Backoff`, `Disabled`), hot reload, `RestartBudget(5, 60s)` |
| M2 | `SurfaceManager` | Per-`(SlotKey, SurfaceName, DisplayId)` mount/park/unmount lifecycle, 60s park TTL, menu click-outside monitor, previous-app focus restore |
| M3 | `BarController` | Builtin 5-section notch-aware bar enablement (yields to custom `bar` plugin), clear-bar WCAG AAA 7:1 contrast tinting and wallpaper resample schedule |
| M4 | `MenuBarReveal` | Per-display logical `Aside` reveal state on top-edge hover, 100 ms pointer/native-bar poll timer |
| M5 | `StateHub` | Ref-counted topic subscriptions (start feed 0->1, stop + clear 1->0), change deduplication, global and scoped replay sessions |
| M6 | `SystemClaims` | Ref-counted menu-bar hide, typed `DockEdge` dock reservation, crash-restore persistence trigger |
| M7 | `InputGates` | Hyper/media key dispatch gates and newest-wins hotkey routing table |
| M10 | `Diagnostics` | Frame-timing ring (p50/p95/p99/max) and bounded event trace ring |
| M11 | `Supervisor` | Child process supervision (`Idle`, `Running`, `BackingOff`, `Terminated`), exit codes 75/76, `RestartBudget(5, 60s)` |