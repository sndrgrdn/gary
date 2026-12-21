# Host Wiring (`gary-shell` and `gary`)

`crates/gary` is the composition root for the shell process: it instantiates
`Arc::new(MacosPlatform::new())` once and injects `Arc<dyn Platform>` into
`gary-shell::run_live_shell_with_daemon` (which delegates to `run_live_shell_with_overlays` with an
empty overlay hook so future overlays can attach without editing `gary-shell`),
`gary-shell::ShellDriver`, `PlatformSymbolProvider`, `doctor`, `permissions`, and `restore-after`.

```text
gary (composition root: MacosPlatform -> Arc<dyn Platform>)
  |
  +--> gary doctor / permissions [check|grant [name|all]|open [name]] / restore-after --> Platform
  +--> gary plugin <list|enable|disable> --> gary_plugins::builtin_plugins() + shell.json
  +--> gary ping|quit|list|stats|summon|hide|toggle|reload|reload-config|trace|
  |         tree|click|hover|scroll|key|action|capture|frames|apply-theme|replay --> gary-socket IPC
  +--> gary app [--headless]
  +--> gary supervise (forwards --config-dir, --support-dir, --socket, --log to the child)
         |
         v
   gary-shell::live::run_live_shell_with_daemon (delegates to run_live_shell_with_overlays; App::windowless().keep_running())
         |  - AppHandle::wake() from gary-socket IPC, scheduler, and pointer observer
         |  - Multi-display notched bar OverlayHandles (set_macos_level 26 <-> 23)
         |  - Plugin surface OverlayHandles and toast OverlayHandle
         |  - Explicit phases: BuiltinBar, SurfaceOverlay, ToastOverlay, PointerMonitor, SchedulerState
         v
   gary-shell::ShellDriver
         +--> gary-core::Shell::step         (pure deterministic state machines)
         +--> gary-shell::feeds::TopicFeedScheduler
         |      (ref-counted feeds, typed TopicPayload dedup, wall-aligned clock, Topic::Plugin)
         +--> gary-shell::inspect            (Tree/Click/Hover/Scroll/Key/Action/Capture/Frames)
         +--> gary-plugins::builtin_plugins  (empty strict registry; BuiltinPlugin::of::<P>() ready for future plugins)
         +--> gary-shell::ui_lower           (UiTree validation and lowering to Rune elements)
         +--> PlatformSymbolProvider         (zero-alloc-hit RwLock symbol cache -> Platform)
         +--> gary-shell::headless           (Rune layout + CPU PNG shared by CLI inspection and layout tests)
```

Global path flags (`--config-dir`, `--root`, `--socket`, `--support-dir`, `--log`) populate
`GaryPaths`. `supervise` spawns the same executable as `gary --config-dir ... --support-dir ...
--socket ... --log ... app`, applying M11 `RestartBudget` and exit handling. `gary app --headless`
runs the same `ShellDriver` with an IPC loop and no Rune windowing. Additional IPC-backed commands
`request-permission`, `apply-theme`, and `replay` are accepted by the protocol.

`gary-socket` is a single-thread non-blocking `poll` server (bounded 64 clients, pipelined
requests, per-phase deadlines, exclusive `flock` startup). Its async handler API queues requests to
the UI thread and returns replies through a wakeable `ReplyMailbox`/`ReplyHandle`, so a slow request
never blocks the poll loop.

`TopicFeedScheduler` manages ref-counted capability feeds at tuned per-topic cadences (with
wall-aligned `clock`), deduplicating typed `TopicPayload` values before publication. Plugin topics
travel as `Topic::Plugin` payloads into the same `StateHub` without polling.

In tests, `FakePlatform` replaces `MacosPlatform` with zero `DriverMode` or `#[cfg(target_os)]`
branches in `gary-shell` or `gary-plugins`.
