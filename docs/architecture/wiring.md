# Host Wiring (`gary-shell` and `gary`)

`crates/gary` is the sole composition root: it instantiates `Arc::new(MacosPlatform::new())` once
and injects `Arc<dyn Platform>` into `gary-shell::ShellDriver`, `gary-caps::CapabilityRegistry`,
`PlatformSymbolProvider`, `doctor`, `permissions`, and `restore-after`.

```text
gary (composition root: MacosPlatform -> Arc<dyn Platform>)
  |
  +--> gary permissions [check|grant|open]  ---> PermissionsPort (flat layer)
  +--> gary doctor / restore-after          ---> Platform
  +--> gary app (event-driven IPC + timer loop with real monotonic & wall clocks)
         |
         v
   gary-shell::ShellDriver (UI thread, single source of truth in Shell)
         |
         +--> gary-core::Shell::step  (pure deterministic state machines)
         +--> gary-script::PluginVm   (prewarmed TSX VMs, Arc<Data> host bridge)
         +--> gary-caps               (@gary/* modules -> Platform + PermissionsPort)
         +--> PlatformSymbolProvider  (zero-alloc-hit RwLock symbol cache -> Platform)
         +--> Rune UI                 (5-section notched bar, SystemMaterial)
```

In tests, `FakePlatform` replaces `MacosPlatform` with zero `DriverMode` or `#[cfg(target_os)]`
branches in `gary-caps` or `gary-shell`.