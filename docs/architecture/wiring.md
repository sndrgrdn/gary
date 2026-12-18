# Host Wiring (`gary-shell` and `gary`)

`crates/gary` is the sole composition root: it instantiates `Arc::new(MacosPlatform::new())` once
and injects `Arc<dyn Platform>` into `gary-shell::run_live_shell`, `gary-shell::ShellDriver`,
`gary-caps::CapabilityRegistry`, `PlatformSymbolProvider`, `doctor`, `permissions`, and
`restore-after`.

```text
gary (composition root: MacosPlatform -> Arc<dyn Platform>)
  |
  +--> gary permissions [check|grant|open]  ---> PermissionsPort (flat layer)
  +--> gary plugin <list|new|enable|disable|install|remove|sync> ---> gary-pkg
  +--> gary doctor / restore-after          ---> Platform
  +--> gary tree|click|hover|scroll|key|action|capture|frames    ---> gary-socket IPC
  +--> gary app [--headless]
         |
         v
   gary-shell::live::run_live_shell (Rune App::windowless().keep_running())
         |  - AppHandle::wake() from gary-socket IPC, scheduler, and pointer observer
         |  - Multi-display notched bar OverlayHandles (set_macos_level 26 <-> 23)
         |  - Dynamic plugin surface OverlayHandles & toast OverlayHandle
         |  - Lock-free single-threaded UI ShellDriver
         v
   gary-shell::ShellDriver
         +--> gary-core::Shell::step      (pure deterministic state machines)
         +--> gary-shell::feeds           (ref-counted 16-topic deduplicating feeds)
         +--> gary-shell::inspect         (Tree/Click/Hover/Scroll/Key/Action/Capture/Frames)
         +--> gary-script::PluginVm       (prewarmed TSX VMs, Arc<Data> host bridge)
         +--> gary-caps                   (all 32 @gary/* modules -> Platform + PermissionsPort)
         +--> PlatformSymbolProvider      (zero-alloc-hit RwLock symbol cache -> Platform)
```

In tests, `FakePlatform` replaces `MacosPlatform` with zero `DriverMode` or `#[cfg(target_os)]`
branches in `gary-caps` or `gary-shell`.