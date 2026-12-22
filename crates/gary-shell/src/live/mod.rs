//! Live Rune native windowing runtime (`App::windowless().keep_running()`, multi-display notched
//! bar overlays, dynamic plugin surface overlays, zero-idle-wake `Condvar` +
//! `AppHandle::wake()` scheduler, desktop pointer menu-bar reveal, and FS config watcher).

mod bridge;
mod insets;
mod overlays;
mod signals;

use std::any::Any;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;

use gary_protocol::ProcessExit;
use gary_socket::SocketError;
use gary_types::{
    DisplayId, Instant, MediaKey, Permission, PermissionState, PluginId, Rect, SurfaceName,
};
use rune::{
    App, AppHandle, AppSpec, Cx, DisplayTarget, El, GpuBudget, NativeDisplayId, OverlayHandle, Tx,
};

pub use bridge::LiveShellBridge;
use bridge::{AtomicPointer, BackgroundSignal, BridgeCallbacks};

use crate::daemon_bridge::{DaemonBridge, DaemonBridgeEvent};
use crate::driver::{
    IpcInbox, OverlayCommand, OverlaySurfaceMetrics, ShellDriver, ShellDriverConfig,
    ShellDriverError, SyncState, start_ipc_server_with_wake,
};
use crate::scheduler::{SchedulerSignal, SchedulerState, config_dir_fingerprint};
pub use crate::scheduler::{monotonic_since, now_wall};
use overlays::apply_overlay_command;
use signals::{LiveTick, drain_live_tick, handle_driver_signal};

thread_local! {
    /// Main UI-thread handle to [`ShellDriver`], accessed lock-free by Rune bar/surface views.
    static UI_DRIVER: RefCell<Option<Rc<RefCell<ShellDriver>>>> = const { RefCell::new(None) };
}

fn with_ui_driver<R>(f: impl FnOnce(&ShellDriver) -> R) -> Option<R> {
    UI_DRIVER.with(|slot| {
        let borrow = slot.borrow();
        let rc = borrow.as_ref()?;
        let drv = rc.try_borrow().ok()?;
        Some(f(&drv))
    })
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct SurfaceOverlayKey {
    plugin: PluginId,
    surface: SurfaceName,
    display: DisplayId,
}

pub(super) struct BarOverlayState {
    pub display: DisplayId,
}

pub(super) struct BarOverlay {
    pub handle: OverlayHandle<BarOverlayState>,
}

pub(super) enum BuiltinBar {
    Disabled,
    Enabled {
        overlays: BTreeMap<DisplayId, BarOverlay>,
    },
}

pub(super) struct SurfaceOverlayState {
    plugin: PluginId,
    surface: SurfaceName,
    bg_tx: mpsc::Sender<BackgroundSignal>,
    app_handle: Arc<OnceLock<AppHandle<LiveAppState>>>,
}

pub(super) enum SurfaceOverlay {
    Parked {
        handle: OverlayHandle<SurfaceOverlayState>,
        focusable: bool,
    },
    Mounted {
        handle: OverlayHandle<SurfaceOverlayState>,
        focusable: bool,
    },
}

impl SurfaceOverlay {
    pub fn handle(&self) -> &OverlayHandle<SurfaceOverlayState> {
        match self {
            Self::Parked { handle, .. } | Self::Mounted { handle, .. } => handle,
        }
    }

    pub const fn focusable(&self) -> bool {
        match self {
            Self::Parked { focusable, .. } | Self::Mounted { focusable, .. } => *focusable,
        }
    }

    pub const fn is_mounted(&self) -> bool {
        matches!(self, Self::Mounted { .. })
    }
}

pub(super) enum PointerMonitor {
    Pending,
    Active(Box<dyn Any>),
    Failed(String),
}

#[derive(Default)]
pub(super) struct OverlayMetricHandles {
    pub bar: Vec<OverlayHandle<BarOverlayState>>,
    pub surfaces: Vec<OverlayHandle<SurfaceOverlayState>>,
}

impl OverlayMetricHandles {
    fn sample(&self) -> Vec<OverlaySurfaceMetrics> {
        let mut metrics = Vec::with_capacity(self.bar.len() + self.surfaces.len());
        metrics.extend(self.bar.iter().map(sample_surface_metrics));
        metrics.extend(self.surfaces.iter().map(sample_surface_metrics));
        metrics
    }
}

/// Opaque root state for Gary's live Rune shell application.
pub struct LiveAppState {
    driver: Rc<RefCell<ShellDriver>>,
    inbox: IpcInbox,
    bg_tx: mpsc::Sender<BackgroundSignal>,
    bg_rx: mpsc::Receiver<BackgroundSignal>,
    app_handle: Arc<OnceLock<AppHandle<Self>>>,
    start_instant: std::time::Instant,
    scheduler: Arc<SchedulerSignal>,
    builtin_bar: BuiltinBar,
    surface_overlays: BTreeMap<SurfaceOverlayKey, SurfaceOverlay>,
    media_keys: SyncState<BTreeSet<MediaKey>>,
    exit_slot: Arc<Mutex<Option<ProcessExit>>>,
    displays_for_ptr: Arc<[(DisplayId, Rect)]>,
    last_pointer: Arc<AtomicPointer>,
    bridge_callbacks: BridgeCallbacks,
    any_surface_mounted: Arc<AtomicBool>,
    desktop_click_active: Arc<AtomicBool>,
    pointer_monitor: PointerMonitor,
    metric_handles: Rc<RefCell<OverlayMetricHandles>>,
    insets_pub: insets::InsetsPublisher,
    daemon_bridge: DaemonBridge,
}

impl LiveAppState {
    fn refresh_metric_handles(&self) {
        let mut handles = self.metric_handles.borrow_mut();
        handles.bar.clear();
        if let BuiltinBar::Enabled { overlays } = &self.builtin_bar {
            handles
                .bar
                .extend(overlays.values().map(|overlay| overlay.handle.clone()));
        }
        handles.surfaces.clear();
        handles.surfaces.extend(
            self.surface_overlays
                .values()
                .map(|overlay| overlay.handle().clone()),
        );
    }
}

pub(super) fn display_target_for(display: &DisplayId) -> DisplayTarget {
    display
        .as_str()
        .strip_prefix("cg-")
        .and_then(|num| num.parse::<u32>().ok())
        .map_or(DisplayTarget::Primary, |id| {
            DisplayTarget::Native(NativeDisplayId::MacOS(id))
        })
}

pub(super) fn bar_view(state: &BarOverlayState, cx: &mut Cx<BarOverlayState>) -> El {
    with_ui_driver(|drv| drv.render_bar_for_display(&state.display, cx)).unwrap_or_else(rune::el)
}

pub(super) fn surface_view(state: &SurfaceOverlayState, cx: &mut Cx<SurfaceOverlayState>) -> El {
    with_ui_driver(|drv| drv.render_surface(&state.plugin, state.surface.as_str(), cx))
        .unwrap_or_else(rune::el)
}

pub(super) fn on_surface_outside_press(
    state: &mut SurfaceOverlayState,
    _button: rune::PointerButton,
    _tx: &mut Tx,
) {
    drop(state.bg_tx.send(BackgroundSignal::OutsidePress));
    if let Some(h) = state.app_handle.get() {
        h.wake();
    }
}

pub(super) fn on_surface_key(
    state: &mut SurfaceOverlayState,
    ev: &rune::KeyEvent,
    _tx: &mut Tx,
) -> bool {
    let key_name = match &ev.key {
        rune::Key::Escape => "escape".to_owned(),
        rune::Key::Enter => "enter".to_owned(),
        rune::Key::Backspace => "backspace".to_owned(),
        rune::Key::Delete => "delete".to_owned(),
        rune::Key::Tab => "tab".to_owned(),
        rune::Key::Up => "up".to_owned(),
        rune::Key::Down => "down".to_owned(),
        rune::Key::Left => "left".to_owned(),
        rune::Key::Right => "right".to_owned(),
        rune::Key::Text(t) if !ev.mods.cmd && !ev.mods.ctrl && !t.is_empty() => t.clone(),
        _ => return false,
    };
    drop(state.bg_tx.send(BackgroundSignal::SurfaceKey {
        plugin: state.plugin.clone(),
        key: key_name,
    }));
    if let Some(h) = state.app_handle.get() {
        h.wake();
    }
    true
}

fn sample_surface_metrics<S: 'static>(handle: &OverlayHandle<S>) -> OverlaySurfaceMetrics {
    let st = handle.surface_stats();
    OverlaySurfaceMetrics {
        name: st.name,
        redraws: st.totals.redraws,
        presents: st.totals.presents,
        presents_per_sec: st.per_second.presents,
        skipped: st.totals.skipped,
        occluded: st.totals.occluded,
    }
}

fn color_scheme_for_theme(theme: &gary_config::Theme) -> rune::ColorScheme {
    let bg = theme
        .colors
        .get("background")
        .copied()
        .unwrap_or(gary_types::Rgba::from_u8(20, 20, 24, 255));
    if bg.relative_luminance() < 0.45 {
        rune::ColorScheme::Dark
    } else {
        rune::ColorScheme::Light
    }
}

fn live_root_view(_state: &LiveAppState, _cx: &mut Cx<LiveAppState>) -> El {
    rune::el()
}

fn accessibility_granted(driver: &Rc<RefCell<ShellDriver>>) -> bool {
    driver
        .borrow()
        .platform()
        .permissions()
        .check(Permission::Accessibility)
        == PermissionState::Granted
}

fn install_pointer_monitor(state: &mut LiveAppState) {
    let should_attempt = match &state.pointer_monitor {
        PointerMonitor::Active(subscription) => {
            let _alive = &**subscription;
            false
        }
        PointerMonitor::Pending => true,
        PointerMonitor::Failed(_) => accessibility_granted(&state.driver),
    };
    if !should_attempt {
        return;
    }
    let Some(handle) = state.app_handle.get() else {
        return;
    };
    let bg_tx_ptr = state.bg_tx.clone();
    let wake_ptr = handle.clone();
    let displays_for_ptr = Arc::clone(&state.displays_for_ptr);
    let last_pointer = Arc::clone(&state.last_pointer);
    let any_mounted = Arc::clone(&state.any_surface_mounted);
    let desktop_click_active = Arc::clone(&state.desktop_click_active);
    let mut last_near_display: Option<DisplayId> = None;
    match handle.observe_desktop_pointer(move |ev| {
        let (px, py) = (f64::from(ev.position().0), f64::from(ev.position().1));
        last_pointer.store(px, py);
        if matches!(ev.kind, rune::DesktopPointerKind::Down(_))
            && (any_mounted.load(Ordering::Relaxed) || desktop_click_active.load(Ordering::Relaxed))
        {
            drop(bg_tx_ptr.send(BackgroundSignal::DesktopClick { x: px, y: py }));
            wake_ptr.wake();
        }
        let matched = displays_for_ptr.iter().find_map(|(id, rect)| {
            let in_x = px >= rect.min_x() && px <= rect.max_x();
            let near_top = py >= rect.min_y() - 1.0 && py <= rect.min_y() + 1.5;
            (in_x && near_top).then(|| id.clone())
        });
        if last_near_display != matched {
            let old_id = std::mem::replace(&mut last_near_display, matched.clone());
            if let Some(old_id) = old_id {
                drop(bg_tx_ptr.send(BackgroundSignal::PointerNearTop {
                    display_id: old_id,
                    near_top: false,
                }));
            }
            if let Some(new_id) = matched {
                drop(bg_tx_ptr.send(BackgroundSignal::PointerNearTop {
                    display_id: new_id,
                    near_top: true,
                }));
            }
            wake_ptr.wake();
        }
    }) {
        Ok(sub) => state.pointer_monitor = PointerMonitor::Active(Box::new(sub)),
        Err(err) => {
            let message = err.to_string();
            let is_new = match &state.pointer_monitor {
                PointerMonitor::Failed(prev) => prev != &message,
                PointerMonitor::Pending | PointerMonitor::Active(_) => true,
            };
            if is_new {
                eprintln!("gary: desktop pointer monitor failed: {message}");
            }
            state.pointer_monitor = PointerMonitor::Failed(message);
        }
    }
}

fn live_poll(state: &mut LiveAppState, _now_secs: f64, _tx: &mut Tx) -> bool {
    install_pointer_monitor(state);

    let now = monotonic_since(state.start_instant);
    let wall = now_wall();
    let mut dirty = false;

    while let Ok(sig) = state.bg_rx.try_recv() {
        match sig {
            BackgroundSignal::ConfigChanged => {
                let (prev, next) = {
                    let mut drv = state.driver.borrow_mut();
                    let prev = drv.shell().theme().clone();
                    drop(drv.reload_from_disk(now, wall));
                    (prev, drv.shell().theme().clone())
                };
                dirty = true;
                if prev != next {
                    if let Some(h) = state.app_handle.get() {
                        h.set_color_scheme(color_scheme_for_theme(&next));
                    }
                    state.bridge_callbacks.emit_theme(&next);
                }
            }
            BackgroundSignal::DaemonTheme { theme, preview } => {
                let applied = {
                    let mut drv = state.driver.borrow_mut();
                    drv.apply_live_theme_with_preview(theme, preview, now, wall);
                    drv.shell().theme().clone()
                };
                dirty = true;
                if let Some(h) = state.app_handle.get() {
                    h.set_color_scheme(color_scheme_for_theme(&applied));
                }
                state.bridge_callbacks.emit_theme(&applied);
            }
            BackgroundSignal::DaemonAction(action) => {
                state.bridge_callbacks.emit_action(&action);
            }
            BackgroundSignal::DesktopClick { x, y } => {
                {
                    let mut drv = state.driver.borrow_mut();
                    dirty |= handle_driver_signal(
                        &mut drv,
                        BackgroundSignal::DesktopClick { x, y },
                        now,
                        wall,
                    );
                }
                state.bridge_callbacks.emit_desktop_click(x, y);
            }
            other => {
                let mut drv = state.driver.borrow_mut();
                dirty |= handle_driver_signal(&mut drv, other, now, wall);
            }
        }
    }

    let LiveTick {
        changed,
        cmds,
        flags,
        actions,
        audio_outputs,
        exited,
        next_wake,
        mounted,
    } = drain_live_tick(state, now, wall);
    dirty |= changed;
    actions
        .iter()
        .for_each(|a| state.bridge_callbacks.emit_action(a));
    for out in audio_outputs {
        state.bridge_callbacks.emit_audio_output(out);
    }
    state.any_surface_mounted.store(mounted, Ordering::Relaxed);
    state.scheduler.set_deadline(next_wake);
    let had_overlay_commands = !cmds.is_empty();
    let mut mounted_this_tick: BTreeSet<SurfaceOverlayKey> = BTreeSet::new();
    for cmd in cmds {
        if let OverlayCommand::MountSurface {
            ref plugin,
            ref surface,
            ref display,
            ..
        } = cmd
        {
            mounted_this_tick.insert(SurfaceOverlayKey {
                plugin: plugin.clone(),
                surface: surface.clone(),
                display: display.clone(),
            });
        }
        apply_overlay_command(state, cmd);
        dirty = true;
    }
    if had_overlay_commands {
        state.refresh_metric_handles();
        if !mounted {
            state.driver.borrow_mut().headless.clear_cached();
        }
        insets::sync_live_insets(state);
    }
    if matches!(state.media_keys, SyncState::Failed { .. }) && accessibility_granted(&state.driver)
    {
        overlays::retry_media_keys(state);
    }
    overlays::repaint_dirty_overlays(state, &flags, &mounted_this_tick);

    if let Some(code) = exited {
        state.insets_pub.clear();
        state.daemon_bridge.clear_insets();
        let exit_guard = state.exit_slot.lock();
        if let Ok(mut slot) = exit_guard {
            *slot = Some(code);
        }
        state.scheduler.shutdown();
        if let Some(app_h) = state.app_handle.get() {
            app_h.quit();
        }
    }

    dirty
}

fn run_scheduler_loop(
    sched_bg: &SchedulerSignal,
    start_instant: std::time::Instant,
    handle_bg: &AppHandle<LiveAppState>,
) {
    let Ok(mut guard) = sched_bg.state.lock() else {
        return;
    };
    let mut fired_deadline: Option<Instant> = None;
    while let SchedulerState::Running { next_wake } = *guard {
        let now = monotonic_since(start_instant);
        let next = match next_wake {
            None => {
                fired_deadline = None;
                sched_bg.cvar.wait(guard).ok()
            }
            Some(deadline) if deadline <= now && fired_deadline != Some(deadline) => {
                fired_deadline = Some(deadline);
                drop(guard);
                handle_bg.wake();
                sched_bg.state.lock().ok()
            }
            Some(deadline) if deadline <= now => sched_bg.cvar.wait(guard).ok(),
            Some(deadline) => {
                fired_deadline = None;
                let wait = Duration::from_nanos(deadline.as_nanos().saturating_sub(now.as_nanos()));
                sched_bg.cvar.wait_timeout(guard, wait).ok().map(|(g, _)| g)
            }
        };
        let Some(next_guard) = next else { break };
        guard = next_guard;
    }
}

/// Runs Gary's live native macOS Rune shell (`App::windowless().keep_running()`) in standalone mode.
pub fn run_live_shell(cfg: ShellDriverConfig) -> Result<ProcessExit, ShellDriverError> {
    run_live_shell_with_daemon(cfg, None)
}

/// Runs Gary's live native macOS Rune shell, optionally bridging theme updates and bar insets
/// over `daemon_socket` (`garyd.sock`).
pub fn run_live_shell_with_daemon(
    cfg: ShellDriverConfig,
    daemon_socket: Option<PathBuf>,
) -> Result<ProcessExit, ShellDriverError> {
    run_live_shell_with_overlays(cfg, daemon_socket, |_| Vec::new())
}

/// Runs Gary's live native macOS Rune shell with additional overlays attached to the shared
/// `rune::App<LiveAppState>`, dropping returned overlay guards after `app.run()` returns.
///
/// Acquires the exclusive `gary-socket` BEFORE booting `ShellDriver` so duplicate instances return
/// [`ShellDriverError::AlreadyRunning`] without mutating desktop claims.
pub fn run_live_shell_with_overlays<F>(
    cfg: ShellDriverConfig,
    daemon_socket: Option<PathBuf>,
    attach_overlays: F,
) -> Result<ProcessExit, ShellDriverError>
where
    F: FnOnce(&mut App<LiveAppState>) -> Vec<Box<dyn Any>>,
{
    run_live_shell_with_bridge(cfg, daemon_socket, |app, _bridge| attach_overlays(app))
}

/// Runs Gary's live native macOS Rune shell with additional overlays attached to the shared
/// `rune::App<LiveAppState>` and a [`LiveShellBridge`] for subscribing to daemon actions/themes
/// and controlling Stay Awake, config reload, and exit.
///
/// Acquires the exclusive `gary-socket` BEFORE booting `ShellDriver` so duplicate instances return
/// [`ShellDriverError::AlreadyRunning`] without mutating desktop claims.
pub fn run_live_shell_with_bridge<F>(
    cfg: ShellDriverConfig,
    daemon_socket: Option<PathBuf>,
    attach_overlays: F,
) -> Result<ProcessExit, ShellDriverError>
where
    F: FnOnce(&mut App<LiveAppState>, LiveShellBridge) -> Vec<Box<dyn Any>>,
{
    let platform_for_cleanup = Arc::clone(&cfg.platform);
    let paths_for_bridge = cfg.paths.clone();
    let socket_path = cfg.paths.socket_path.clone();
    let config_dir: PathBuf = cfg.paths.config_dir.clone();
    let insets_path = cfg.paths.insets_file();
    let display_rects: Arc<[(DisplayId, Rect)]> = cfg
        .displays
        .iter()
        .map(|d| (d.id.clone(), d.frame))
        .collect();

    let app_handle_once: Arc<OnceLock<AppHandle<LiveAppState>>> = Arc::new(OnceLock::new());

    // 1. Acquire exclusive IPC socket FIRST so duplicate instances never touch desktop state.
    let wake_for_ipc = Arc::clone(&app_handle_once);
    let (_ipc_server, inbox) = start_ipc_server_with_wake(socket_path.clone(), move || {
        if let Some(handle) = wake_for_ipc.get() {
            handle.wake();
        }
    })
    .map_err(|e| match e {
        SocketError::AlreadyRunning(p) => ShellDriverError::AlreadyRunning(p),
        other => ShellDriverError::Config(format!("IPC server failed: {other}")),
    })?;

    // 2. Boot ShellDriver on the main UI thread.
    let driver = Rc::new(RefCell::new(ShellDriver::boot(cfg)?));
    let wake_for_cmd = Arc::clone(&app_handle_once);
    let wake_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if let Some(handle) = wake_for_cmd.get() {
            handle.wake();
        }
    });
    driver.borrow_mut().set_command_wake(wake_cb);
    let metric_handles = Rc::new(RefCell::new(OverlayMetricHandles::default()));
    let handles_for_sampler = Rc::clone(&metric_handles);
    driver
        .borrow_mut()
        .set_overlay_metrics_sampler(Box::new(move || handles_for_sampler.borrow().sample()));
    let initial_wake = driver.borrow().next_wake_deadline();

    let exit_slot: Arc<Mutex<Option<ProcessExit>>> = Arc::new(Mutex::new(None));
    let scheduler = Arc::new(SchedulerSignal::new(initial_wake));
    #[expect(
        clippy::disallowed_methods,
        reason = "live runtime driver anchors monotonic clock at startup"
    )]
    let start_instant = std::time::Instant::now();

    let (bg_tx, bg_rx) = mpsc::channel::<BackgroundSignal>();
    let any_surface_mounted = Arc::new(AtomicBool::new(false));
    let desktop_click_active = Arc::new(AtomicBool::new(false));
    let last_pointer = Arc::new(AtomicPointer::default());
    let bridge_callbacks = BridgeCallbacks::default();

    let bridge = LiveShellBridge::new(
        Rc::clone(&driver),
        Arc::clone(&platform_for_cleanup),
        paths_for_bridge,
        bg_tx.clone(),
        Arc::clone(&app_handle_once),
        Arc::clone(&display_rects),
        Arc::clone(&last_pointer),
        Arc::clone(&desktop_click_active),
        bridge_callbacks.clone(),
    );

    let mut spec = AppSpec::without_init("Gary", (1.0, 1.0), live_root_view);
    spec.poll = Some(live_poll);

    let driver_for_init = Rc::clone(&driver);
    let exit_for_init = Arc::clone(&exit_slot);
    let scheduler_for_init = Arc::clone(&scheduler);
    let handle_for_init = Arc::clone(&app_handle_once);
    let bg_tx_for_init = bg_tx.clone();
    let displays_for_ptr = Arc::clone(&display_rects);
    let last_pointer_for_init = Arc::clone(&last_pointer);
    let any_mounted_for_init = Arc::clone(&any_surface_mounted);
    let desktop_click_for_init = Arc::clone(&desktop_click_active);
    let metric_handles_for_init = Rc::clone(&metric_handles);
    let daemon_bridge = match daemon_socket {
        Some(sock) => {
            let bg_tx_daemon = bg_tx.clone();
            let wake_daemon = Arc::clone(&app_handle_once);
            DaemonBridge::connect_or_standalone(&sock, move |event| {
                let signal = match event {
                    DaemonBridgeEvent::Theme { theme, preview } => {
                        BackgroundSignal::DaemonTheme { theme, preview }
                    }
                    DaemonBridgeEvent::Action(action) => BackgroundSignal::DaemonAction(action),
                };
                drop(bg_tx_daemon.send(signal));
                if let Some(h) = wake_daemon.get() {
                    h.wake();
                }
            })
        }
        None => DaemonBridge::standalone(driver.borrow().shell().theme().clone()),
    };

    let mut app = App::new_with(spec, move || {
        UI_DRIVER.with(|slot| {
            *slot.borrow_mut() = Some(Rc::clone(&driver_for_init));
        });

        LiveAppState {
            driver: driver_for_init,
            inbox,
            bg_tx: bg_tx_for_init,
            bg_rx,
            app_handle: handle_for_init,
            start_instant,
            scheduler: scheduler_for_init,
            builtin_bar: BuiltinBar::Disabled,
            surface_overlays: BTreeMap::new(),
            media_keys: SyncState::InSync {
                applied: BTreeSet::new(),
            },
            exit_slot: exit_for_init,
            displays_for_ptr,
            last_pointer: last_pointer_for_init,
            bridge_callbacks,
            any_surface_mounted: any_mounted_for_init,
            desktop_click_active: desktop_click_for_init,
            pointer_monitor: PointerMonitor::Pending,
            metric_handles: metric_handles_for_init,
            insets_pub: insets::InsetsPublisher::new(insets_path, std::process::id()),
            daemon_bridge,
        }
    })
    .windowless()
    .keep_running()
    .image_gpu_budget(Some(GpuBudget {
        resident: 96 * 1024 * 1024,
        volatile: 128 * 1024 * 1024,
    }));

    let overlay_guards = attach_overlays(&mut app, bridge);
    let handle = app.handle();
    handle.set_color_scheme(color_scheme_for_theme(driver.borrow().shell().theme()));
    drop(app_handle_once.set(handle.clone()));

    // Zero-idle-wake Condvar deadline scheduler: sleeps unbounded when no deadline is armed.
    let sched_bg = Arc::clone(&scheduler);
    let handle_bg = handle.clone();
    let bg_thread = std::thread::Builder::new()
        .name("gary-scheduler".to_owned())
        .spawn(move || run_scheduler_loop(&sched_bg, start_instant, &handle_bg));

    // Isolated config-dir watcher: 0 Hz kqueue EVFILT_VNODE via Platform, falling back to 500ms
    // polling only on platforms without native directory watching.
    let bg_tx_watch = bg_tx.clone();
    let handle_watch = handle.clone();
    let last_fp_watch = Arc::new(Mutex::new(config_dir_fingerprint(&config_dir)));
    let watch_dir = config_dir.clone();
    let on_dir_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let fp = config_dir_fingerprint(&watch_dir);
        let changed = {
            let Ok(mut prev) = last_fp_watch.lock() else {
                return;
            };
            if *prev == fp {
                false
            } else {
                *prev = fp;
                true
            }
        };
        if changed {
            drop(bg_tx_watch.send(BackgroundSignal::ConfigChanged));
            handle_watch.wake();
        }
    });
    let native_watch =
        platform_for_cleanup.watch_directory(&config_dir, Arc::clone(&on_dir_change));
    let (watch_stop_tx, watch_thread) = if native_watch.is_some() {
        (None, None)
    } else {
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let fallback_cb = Arc::clone(&on_dir_change);
        let th = std::thread::Builder::new()
            .name("gary-config-watch".to_owned())
            .spawn(move || {
                while let Err(mpsc::RecvTimeoutError::Timeout) =
                    stop_rx.recv_timeout(Duration::from_millis(500))
                {
                    fallback_cb();
                }
            })
            .ok();
        (Some(stop_tx), th)
    };

    handle.wake();
    app.run();

    drop(overlay_guards);
    drop(platform_for_cleanup.set_media_key_claims(std::collections::BTreeSet::new(), None));
    UI_DRIVER.with(|slot| {
        *slot.borrow_mut() = None;
    });
    scheduler.shutdown();
    drop(native_watch);
    drop(watch_stop_tx);
    if let Ok(th) = bg_thread {
        drop(th.join());
    }
    if let Some(th) = watch_thread {
        drop(th.join());
    }
    driver.borrow_mut().drain_plugin_logs();

    let code = exit_slot
        .lock()
        .ok()
        .and_then(|g| *g)
        .unwrap_or(ProcessExit::Ok);
    Ok(code)
}
