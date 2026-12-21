//! Live Rune native windowing runtime (`App::windowless().keep_running()`, multi-display notched
//! bar overlays, dynamic plugin surface overlays, zero-idle-wake `Condvar` +
//! `AppHandle::wake()` scheduler, desktop pointer menu-bar reveal, and FS config watcher).

mod insets;
mod overlays;

use std::any::Any;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;

use gary_config::GaryPaths;
use gary_core::Event;
use gary_protocol::ProcessExit;
use gary_socket::SocketError;
use gary_types::{
    AwakeMode, CapabilityName, DisplayId, Instant, MediaKey, Permission, PermissionState, Platform,
    PluginId, Rect, SurfaceName, Topic, TopicCapability, TopicPayload,
};
use rune::{App, AppHandle, AppSpec, Cx, DisplayTarget, El, NativeDisplayId, OverlayHandle, Tx};

use crate::daemon_bridge::{DaemonBridge, DaemonBridgeEvent};
use crate::driver::{
    IpcInbox, OverlaySurfaceMetrics, ShellDriver, ShellDriverConfig, ShellDriverError, SyncState,
    start_ipc_server_with_wake,
};
use crate::scheduler::{SchedulerSignal, SchedulerState, config_dir_fingerprint};
pub use crate::scheduler::{monotonic_since, now_wall};
use overlays::apply_overlay_command;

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

pub(super) enum BackgroundSignal {
    ConfigChanged,
    DaemonTheme {
        theme: gary_config::Theme,
        preview: bool,
    },
    DaemonAction(String),
    PowerChanged(AwakeMode),
    Quit,
    PointerNearTop {
        display_id: DisplayId,
        near_top: bool,
    },
    OutsidePress,
    DesktopClick {
        x: f64,
        y: f64,
    },
    SurfaceKey {
        plugin: PluginId,
        key: String,
    },
    MediaKey(gary_types::MediaKeyEvent),
}

type ActionCallback = Rc<dyn Fn(&str)>;
type ThemeCallback = Rc<dyn Fn(&gary_config::Theme)>;

#[derive(Clone, Default)]
struct BridgeCallbacks {
    action: Rc<RefCell<Option<ActionCallback>>>,
    theme: Rc<RefCell<Option<ThemeCallback>>>,
}

/// UI-thread handle allowing attached overlays (such as the launcher) to subscribe to live
/// daemon actions and theme changes, read shell context, and control Stay Awake/reload/quit.
#[derive(Clone)]
pub struct LiveShellBridge {
    driver: Rc<RefCell<ShellDriver>>,
    platform: Arc<dyn Platform>,
    paths: GaryPaths,
    bg_tx: mpsc::Sender<BackgroundSignal>,
    app_handle: Arc<OnceLock<AppHandle<LiveAppState>>>,
    displays_for_ptr: Arc<[(DisplayId, Rect)]>,
    last_pointer: Arc<Mutex<Option<(f64, f64)>>>,
    callbacks: BridgeCallbacks,
}

impl LiveShellBridge {
    /// Registers a UI-thread callback invoked for every `BusMessage::Action` delivered by `garyd`.
    pub fn on_action(&self, cb: impl Fn(&str) + 'static) {
        *self.callbacks.action.borrow_mut() = Some(Rc::new(cb));
    }

    /// Registers a UI-thread callback invoked after the live shell applies a theme change.
    pub fn on_theme(&self, cb: impl Fn(&gary_config::Theme) + 'static) {
        *self.callbacks.theme.borrow_mut() = Some(Rc::new(cb));
    }

    /// Returns the currently active shell [`gary_config::Theme`].
    #[must_use]
    pub fn theme(&self) -> gary_config::Theme {
        self.driver.borrow().shell().theme().clone()
    }

    /// Returns the shared [`Platform`] handle backing the live shell.
    #[must_use]
    pub fn platform(&self) -> Arc<dyn Platform> {
        Arc::clone(&self.platform)
    }

    /// Returns the resolved [`GaryPaths`] for the live shell.
    #[must_use]
    pub fn paths(&self) -> GaryPaths {
        self.paths.clone()
    }

    /// Updates the OS Stay Awake assertion and publishes `TopicPayload::Power` through
    /// `ShellDriver` so subscribers such as `gary.indicators` refresh immediately.
    pub fn set_stay_awake(&self, mode: AwakeMode) {
        if let Err(err) = self.platform.set_stay_awake(mode) {
            eprintln!("gary: stay awake: {err}");
        }
        let actual = self.platform.stay_awake_mode();
        drop(self.bg_tx.send(BackgroundSignal::PowerChanged(actual)));
        self.wake();
    }

    /// Enqueues a disk config/theme reload on the live shell loop.
    pub fn reload_config(&self) {
        drop(self.bg_tx.send(BackgroundSignal::ConfigChanged));
        self.wake();
    }

    /// Enqueues a clean shell exit on the live shell loop.
    pub fn quit(&self) {
        drop(self.bg_tx.send(BackgroundSignal::Quit));
        self.wake();
    }

    /// Returns the frame of the display containing the most recently observed pointer position,
    /// falling back to the primary display frame.
    #[must_use]
    pub fn display_frame_for_pointer(&self) -> Option<Rect> {
        let ptr = self.last_pointer.lock().ok().and_then(|g| *g);
        if let Some((px, py)) = ptr
            && let Some((_, rect)) = self.displays_for_ptr.iter().find(|(_, rect)| {
                px >= rect.min_x() && px <= rect.max_x() && py >= rect.min_y() && py <= rect.max_y()
            })
        {
            return Some(*rect);
        }
        self.displays_for_ptr.first().map(|(_, rect)| *rect)
    }

    fn wake(&self) {
        if let Some(h) = self.app_handle.get() {
            h.wake();
        }
    }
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
    last_pointer: Arc<Mutex<Option<(f64, f64)>>>,
    bridge_callbacks: BridgeCallbacks,
    any_surface_mounted: Arc<AtomicBool>,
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
    let last_near_display: Arc<Mutex<Option<DisplayId>>> = Arc::new(Mutex::new(None));
    match handle.observe_desktop_pointer(move |ev| {
        let (px, py) = (f64::from(ev.position().0), f64::from(ev.position().1));
        if let Ok(mut pos) = last_pointer.lock() {
            *pos = Some((px, py));
        }
        if matches!(ev.kind, rune::DesktopPointerKind::Down(_))
            && any_mounted.load(Ordering::Relaxed)
        {
            drop(bg_tx_ptr.send(BackgroundSignal::DesktopClick { x: px, y: py }));
            wake_ptr.wake();
        }
        let matched = displays_for_ptr.iter().find_map(|(id, rect)| {
            let in_x = px >= rect.min_x() && px <= rect.max_x();
            let near_top = py >= rect.min_y() - 1.0 && py <= rect.min_y() + 1.5;
            (in_x && near_top).then(|| id.clone())
        });
        let transition = {
            let Ok(mut prev) = last_near_display.lock() else {
                return;
            };
            if *prev == matched {
                None
            } else {
                let old_id = std::mem::replace(&mut *prev, matched.clone());
                Some((old_id, matched))
            }
        };
        if let Some((old_id, new_id)) = transition {
            if let Some(old_id) = old_id {
                drop(bg_tx_ptr.send(BackgroundSignal::PointerNearTop {
                    display_id: old_id,
                    near_top: false,
                }));
            }
            if let Some(new_id) = new_id {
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

fn handle_driver_signal(
    drv: &mut ShellDriver,
    sig: BackgroundSignal,
    now: Instant,
    wall: gary_types::WallTime,
) -> bool {
    match sig {
        BackgroundSignal::PowerChanged(mode) => {
            let Some(tc) = TopicCapability::try_new(CapabilityName::Power) else {
                return false;
            };
            drv.dispatch(
                now,
                wall,
                Event::TopicPublished {
                    topic: Topic::Capability(tc),
                    value: TopicPayload::Power(mode),
                },
            );
            true
        }
        BackgroundSignal::Quit => {
            drv.dispatch(
                now,
                wall,
                Event::ShutdownRequested {
                    exit: ProcessExit::Ok,
                },
            );
            true
        }
        BackgroundSignal::PointerNearTop {
            display_id,
            near_top,
        } => {
            let ev = if near_top {
                Event::TopEdgeEntered {
                    display: display_id,
                    native_menu_bar_shown: true,
                }
            } else {
                Event::MenuBarRevealSampled {
                    display: display_id,
                    pointer_in_band: false,
                    native_menu_bar_revealed: false,
                }
            };
            drv.dispatch(now, wall, ev);
            true
        }
        BackgroundSignal::OutsidePress => {
            drv.dismiss_open_surfaces(now, wall);
            true
        }
        BackgroundSignal::DesktopClick { x, y } => drv.handle_desktop_click(now, wall, x, y),
        BackgroundSignal::SurfaceKey { plugin, key } => {
            if key == "escape" {
                drv.dismiss_open_surfaces(now, wall);
            }
            drv.flush_plugin_events(now, wall);
            drv.mark_plugin_dirty(&plugin);
            true
        }
        BackgroundSignal::MediaKey(ev) => {
            if drv
                .shell()
                .input_gates()
                .media_key_targets(ev.key)
                .is_empty()
            {
                return false;
            }
            drv.dispatch(
                now,
                wall,
                Event::MediaKeyPressed {
                    key: ev.key,
                    down: ev.down,
                    repeat: ev.is_repeat,
                    modifiers: ev.modifiers,
                },
            );
            true
        }
        BackgroundSignal::ConfigChanged
        | BackgroundSignal::DaemonTheme { .. }
        | BackgroundSignal::DaemonAction(_) => false,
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
                if prev != next
                    && let Some(cb) = state.bridge_callbacks.theme.borrow().clone()
                {
                    cb(&next);
                }
            }
            BackgroundSignal::DaemonTheme { theme, preview } => {
                let applied = {
                    let mut drv = state.driver.borrow_mut();
                    drv.apply_live_theme_with_preview(theme, preview, now, wall);
                    drv.shell().theme().clone()
                };
                dirty = true;
                if let Some(cb) = state.bridge_callbacks.theme.borrow().clone() {
                    cb(&applied);
                }
            }
            BackgroundSignal::DaemonAction(action) => {
                if let Some(cb) = state.bridge_callbacks.action.borrow().clone() {
                    cb(&action);
                }
            }
            other => {
                let mut drv = state.driver.borrow_mut();
                dirty |= handle_driver_signal(&mut drv, other, now, wall);
            }
        }
    }

    let (overlay_cmds, dirty_flags, exited, next_wake, mounted) = {
        let mut drv = state.driver.borrow_mut();
        let ipc_count = drv.drain_ipc(&state.inbox, now, wall);
        let timer_count = drv.fire_due_timers(now, wall);
        let feed_count = drv.tick_feeds(now, wall);
        let plugin_dirty = drv.flush_plugin_events(now, wall);
        dirty |= ipc_count > 0 || timer_count > 0 || feed_count > 0 || plugin_dirty;
        let cmds = drv.drain_overlay_commands();
        let flags = drv.take_dirty_overlays();
        let exited = drv.exited();
        let next_wake = drv.next_wake_deadline();
        let mounted = drv.has_any_surface_mounted();
        (cmds, flags, exited, next_wake, mounted)
    };
    state.any_surface_mounted.store(mounted, Ordering::Relaxed);
    state.scheduler.set_deadline(next_wake);

    let had_overlay_commands = !overlay_cmds.is_empty();
    for cmd in overlay_cmds {
        apply_overlay_command(state, cmd);
        dirty = true;
    }
    if had_overlay_commands {
        state.refresh_metric_handles();
    }
    if had_overlay_commands || dirty {
        insets::sync_live_insets(state);
    }

    let want_media_retry = matches!(state.media_keys, SyncState::Failed { .. });
    if want_media_retry && accessibility_granted(&state.driver) {
        overlays::retry_media_keys(state);
    }

    overlays::repaint_dirty_overlays(state, &dirty_flags);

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
    let last_pointer = Arc::new(Mutex::new(None));
    let bridge_callbacks = BridgeCallbacks::default();

    let bridge = LiveShellBridge {
        driver: Rc::clone(&driver),
        platform: Arc::clone(&platform_for_cleanup),
        paths: paths_for_bridge,
        bg_tx: bg_tx.clone(),
        app_handle: Arc::clone(&app_handle_once),
        displays_for_ptr: Arc::clone(&display_rects),
        last_pointer: Arc::clone(&last_pointer),
        callbacks: bridge_callbacks.clone(),
    };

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
            pointer_monitor: PointerMonitor::Pending,
            metric_handles: metric_handles_for_init,
            insets_pub: insets::InsetsPublisher::new(insets_path, std::process::id()),
            daemon_bridge,
        }
    })
    .windowless()
    .keep_running();

    let overlay_guards = attach_overlays(&mut app, bridge);
    let handle = app.handle();
    drop(app_handle_once.set(handle.clone()));

    // Zero-idle-wake Condvar deadline scheduler: sleeps unbounded when no deadline is armed.
    let sched_bg = Arc::clone(&scheduler);
    let handle_bg = handle.clone();
    let bg_thread = std::thread::Builder::new()
        .name("gary-scheduler".to_owned())
        .spawn(move || run_scheduler_loop(&sched_bg, start_instant, &handle_bg));

    // Isolated config-dir watcher thread; never blocks or polls the main scheduler.
    let (watch_stop_tx, watch_stop_rx) = mpsc::channel::<()>();
    let bg_tx_watch = bg_tx.clone();
    let handle_watch = handle.clone();
    let config_watch_dir = config_dir;
    let watch_thread = std::thread::Builder::new()
        .name("gary-config-watch".to_owned())
        .spawn(move || {
            let mut last_fp = config_dir_fingerprint(&config_watch_dir);
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                watch_stop_rx.recv_timeout(Duration::from_millis(500))
            {
                let fp = config_dir_fingerprint(&config_watch_dir);
                if fp != last_fp {
                    last_fp = fp;
                    drop(bg_tx_watch.send(BackgroundSignal::ConfigChanged));
                    handle_watch.wake();
                }
            }
        });

    handle.wake();
    app.run();

    drop(overlay_guards);
    drop(platform_for_cleanup.set_media_key_claims(std::collections::BTreeSet::new(), None));
    UI_DRIVER.with(|slot| {
        *slot.borrow_mut() = None;
    });
    scheduler.shutdown();
    drop(watch_stop_tx);
    if let Ok(th) = bg_thread {
        drop(th.join());
    }
    if let Ok(th) = watch_thread {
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
