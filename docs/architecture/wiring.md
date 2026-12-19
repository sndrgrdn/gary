# Host Wiring (`gary-shell` and `gary`)

`crates/gary` is the sole composition root: it instantiates `Arc::new(MacosPlatform::new())` once
and injects `Arc<dyn Platform>` into `gary-shell::run_live_shell`, `gary-shell::ShellDriver`,
`gary-caps::CapabilityRegistry`, `PlatformSymbolProvider`, `doctor`, `permissions`, `restore-after`,
and `plugin check --png` symbol rendering.

```text
gary (composition root: MacosPlatform -> Arc<dyn Platform>)
  |
  +--> gary doctor / permissions [check|grant [name|all]|open [name]] / restore-after --> Platform
  +--> gary plugin <list|new|check|api|enable|disable|install|remove|sync> --> gary-pkg / gary-shell::check
  |      (plugin check [--no-typecheck] [--tree] [--png <path>] [--size WxH]; plugin api [topic])
  +--> gary ping|quit|list|stats|summon|hide|toggle|reload|rescan|reload-config|call|trace|
  |         tree|click|hover|scroll|key|action|capture|frames|apply-theme|replay --> gary-socket IPC
  +--> gary app [--headless]
  +--> gary supervise (forwards --config-dir, --support-dir, --socket, --log to the child)
         |
         v
   gary-shell::live::run_live_shell (App::windowless().keep_running())
         |  - AppHandle::wake() from gary-socket IPC, scheduler, and pointer observer
         |  - Multi-display notched bar OverlayHandles (set_macos_level 26 <-> 23)
         |  - Dynamic plugin surface OverlayHandles and toast OverlayHandle
         |  - Explicit phases: BuiltinBar, SurfaceOverlay, ToastOverlay, PointerMonitor, SchedulerState
         v
   gary-shell::ShellDriver
         +--> gary-core::Shell::step      (pure deterministic state machines)
         +--> gary-shell::feeds::TopicFeedScheduler
         |      (ref-counted feeds, typed TopicPayload dedup, wall-aligned clock, Topic::Plugin)
         +--> gary-shell::inspect         (Tree/Click/Hover/Scroll/Key/Action/Capture/Frames)
         +--> gary-script::PluginVm       (prewarmed TSX VMs, Arc<Data> host bridge, coalesced @gary/storage)
         +--> gary-caps                   (32 capabilities: 26 host services, 31 ModuleSpecs -> Platform + PermissionsPort)
         +--> PlatformSymbolProvider      (zero-alloc-hit RwLock symbol cache -> Platform)
         +--> gary-shell::headless        (Rune layout + CPU PNG shared by CLI inspection and layout tests)
```

Global path flags (`--config-dir`, `--root`, `--socket`, `--support-dir`, `--log`) populate
`GaryPaths`. `supervise` spawns the same executable as `gary --config-dir ... --support-dir ...
--socket ... --log ... app`, applying M11 `RestartBudget` and exit handling; `gary app --headless`
runs the same `ShellDriver` with an IPC loop and no Rune windowing. Additional IPC-backed commands
`request-permission`, `apply-theme`, and `replay` are accepted by the protocol.

`gary-socket` is a single-thread non-blocking `poll` server (bounded 64 clients, pipelined
requests, per-phase deadlines, exclusive `flock` startup). Its async handler API queues requests to
the UI thread and returns replies through a wakeable `ReplyMailbox`/`ReplyHandle`, so a slow plugin
call never blocks the poll loop. `@gary/storage` writes coalesce in memory per plugin in
`PluginStorageEntry`, flush atomically via temp-file rename on `HostBridge::flush_storage` and on
drop, and never perform synchronous disk writes from plugin `set`/`remove` calls.

`TopicFeedScheduler` manages ref-counted capability feeds at tuned per-topic cadences (with
wall-aligned `clock`), deduplicating typed `TopicPayload` values before publication; plugin topics
travel as `Topic::Plugin` payloads into the same `StateHub` without polling. `gary-caps` exposes 32
capabilities: 31 `ModuleSpec` entries in `api::MODULE_SPECS` (5 always-on core modules plus 26
capability host modules), 26 capabilities with host services, and 6 topic-only capabilities without
a host module (`Battery`, `Clock`, `Focus`, `MediaKeys`, `Session`, `System`).

In tests, `FakePlatform` replaces `MacosPlatform` with zero `DriverMode` or `#[cfg(target_os)]`
branches in `gary-caps` or `gary-shell`.