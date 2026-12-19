//! Live Rune native windowing runtime (`App::windowless().keep_running()`, multi-display notched
//! bar overlays, dynamic plugin surface overlays, toast overlay, zero-idle-wake `Condvar` +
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

use gary_core::Event;
use gary_protocol::ProcessExit;
use gary_socket::SocketError;
use gary_types::{
    DisplayId, Hotkey, Instant, MediaKey, Permission, PermissionState, Rect, SlotKey, SurfaceName,
};
use rune::{
    Align, App, AppHandle, AppSpec, Cx, DisplayTarget, El, KeyPolicy, NativeDisplayId,
    OverlayHandle, OverlayInput, OverlayOptions, OverlaySpec, ScreenEdge, Tx,
};

use crate::daemon_bridge::DaemonBridge;
use crate::driver::{
    IpcInbox, OverlaySurfaceMetrics, ShellDriver, ShellDriverConfig, ShellDriverError, SyncState,
    start_ipc_server_with_wake,
};
use crate::scheduler::{SchedulerSignal, SchedulerState, config_dir_fingerprint};
pub use crate::scheduler::{monotonic_since, now_wall};
use overlays::apply_overlay_command;

thread_local! {
    /// Main UI-thread handle to [`ShellDriver`], accessed lock-free by Rune bar/surface/toast views.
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
    slot: SlotKey,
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
    slot: SlotKey,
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

pub(super) struct ToastOverlayState;

pub(super) enum ToastOverlay {
    Uncreated,
    Hidden(OverlayHandle<ToastOverlayState>),
    Visible(OverlayHandle<ToastOverlayState>),
}

pub(super) enum PointerMonitor {
    Pending,
    Active(Box<dyn Any>),
    Failed(String),
}

pub(super) enum BackgroundSignal {
    ConfigChanged,
    DaemonTheme(gary_config::Theme),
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
        slot: SlotKey,
        key: String,
    },
    HotkeyPressed {
        hotkey: Hotkey,
    },
    MediaKey(gary_types::MediaKeyEvent),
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

pub(super) struct LiveAppState {
    driver: Rc<RefCell<ShellDriver>>,
    inbox: IpcInbox,
    bg_tx: mpsc::Sender<BackgroundSignal>,
    bg_rx: mpsc::Receiver<BackgroundSignal>,
    app_handle: Arc<OnceLock<AppHandle<Self>>>,
    start_instant: std::time::Instant,
    scheduler: Arc<SchedulerSignal>,
    builtin_bar: BuiltinBar,
    surface_overlays: BTreeMap<SurfaceOverlayKey, SurfaceOverlay>,
    registered_shortcuts: BTreeMap<(SlotKey, String), rune::ShortcutId>,
    media_keys: SyncState<BTreeSet<MediaKey>>,
    toast_overlay: ToastOverlay,
    exit_slot: Arc<Mutex<Option<ProcessExit>>>,
    displays_for_ptr: Arc<Vec<(DisplayId, Rect)>>,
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
    with_ui_driver(|drv| drv.render_surface(&state.slot, state.surface.as_str(), cx))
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
        slot: state.slot.clone(),
        key: key_name,
    }));
    if let Some(h) = state.app_handle.get() {
        h.wake();
    }
    true
}

pub(super) fn toast_view(_state: &ToastOverlayState, cx: &mut Cx<ToastOverlayState>) -> El {
    with_ui_driver(|drv| drv.render_toasts(cx)).unwrap_or_else(rune::el)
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
    let any_mounted = Arc::clone(&state.any_surface_mounted);
    let last_near_display: Arc<Mutex<Option<DisplayId>>> = Arc::new(Mutex::new(None));
    match handle.observe_desktop_pointer(move |ev| {
        let (px, py) = (f64::from(ev.position().0), f64::from(ev.position().1));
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
        if let Ok(mut prev) = last_near_display.lock()
            && *prev != matched
        {
            if let Some(old_id) = prev.take() {
                drop(bg_tx_ptr.send(BackgroundSignal::PointerNearTop {
                    display_id: old_id,
                    near_top: false,
                }));
            }
            if let Some(new_id) = matched {
                drop(bg_tx_ptr.send(BackgroundSignal::PointerNearTop {
                    display_id: new_id.clone(),
                    near_top: true,
                }));
                *prev = Some(new_id);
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

fn live_poll(state: &mut LiveAppState, now_secs: f64, tx: &mut Tx) -> bool {
    install_pointer_monitor(state);

    let now = monotonic_since(state.start_instant);
    let wall = now_wall();
    let mut dirty = false;

    while let Ok(sig) = state.bg_rx.try_recv() {
        let mut drv = state.driver.borrow_mut();
        match sig {
            BackgroundSignal::ConfigChanged => {
                drop(drv.reload_from_disk(now, wall));
                dirty = true;
            }
            BackgroundSignal::DaemonTheme(theme) => {
                drv.apply_live_theme(theme, now, wall);
                dirty = true;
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
                dirty = true;
            }
            BackgroundSignal::OutsidePress => {
                drv.dispatch(now, wall, Event::ClickOutside);
                dirty = true;
            }
            BackgroundSignal::DesktopClick { x, y } => {
                if drv.handle_desktop_click(now, wall, x, y) {
                    dirty = true;
                }
            }
            BackgroundSignal::SurfaceKey { slot, key } => {
                let handled =
                    drv.call_slot_json(&slot, "onKey", &[serde_json::Value::String(key.clone())]);
                if key == "escape" && handled.is_none() {
                    drv.dispatch(now, wall, Event::ClickOutside);
                }
                drv.flush_capability_commands(now, wall);
                drv.mark_slot_dirty(&slot);
                dirty = true;
            }
            BackgroundSignal::HotkeyPressed { hotkey } => {
                drv.dispatch(now, wall, Event::HotkeyPressed { hotkey });
                dirty = true;
            }
            BackgroundSignal::MediaKey(ev) => {
                if !drv
                    .shell()
                    .input_gates()
                    .media_key_targets(ev.key)
                    .is_empty()
                {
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
                    dirty = true;
                }
            }
        }
    }

    let (overlay_cmds, dirty_flags, has_toasts, exited, next_wake, mounted) = {
        let mut drv = state.driver.borrow_mut();
        let ipc_count = drv.drain_ipc(&state.inbox, now, wall);
        let timer_count = drv.fire_due_timers(now, wall);
        let feed_count = drv.tick_feeds(now, wall);
        let vm_dirty = drv.poll_vms(now_secs, tx);
        drv.flush_capability_commands(now, wall);
        dirty |= ipc_count > 0 || timer_count > 0 || feed_count > 0 || vm_dirty;
        let cmds = drv.drain_overlay_commands();
        let flags = drv.take_dirty_overlays();
        let has_toasts = !drv.toasts().is_empty();
        let exited = drv.exited();
        let next_wake = drv.next_wake_deadline();
        let mounted = drv.has_any_surface_mounted();
        (cmds, flags, has_toasts, exited, next_wake, mounted)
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
    let want_hyper_retry = state.driver.borrow().needs_hyperkey_retry();
    if (want_media_retry || want_hyper_retry) && accessibility_granted(&state.driver) {
        if want_hyper_retry {
            state.driver.borrow_mut().retry_hyperkey_if_needed();
        }
        if want_media_retry {
            overlays::retry_media_keys(state);
        }
    }

    update_toast_overlay(state, has_toasts, dirty_flags.toasts_dirty);

    if dirty_flags.bar_dirty
        && let BuiltinBar::Enabled { overlays } = &state.builtin_bar
    {
        for overlay in overlays.values() {
            overlay.handle.update(|_, tx| {
                tx.instant();
            });
        }
    }
    if !dirty_flags.dirty_surfaces.is_empty() {
        for (key, overlay) in &state.surface_overlays {
            if dirty_flags.dirty_surfaces.contains(&key.slot) && overlay.is_mounted() {
                if let Some((placement, width, height)) = overlays::remeasure_surface(state, key) {
                    overlay.handle().set_placement(Some(placement));
                    overlay.handle().resize((width, height));
                }
                overlay.handle().update(|_, _| {});
            }
        }
    }

    if let Some(code) = exited {
        state.insets_pub.clear();
        state.daemon_bridge.clear_insets();
        if let Ok(mut slot) = state.exit_slot.lock() {
            *slot = Some(code);
        }
        state.scheduler.shutdown();
        if let Some(app_h) = state.app_handle.get() {
            app_h.quit();
        }
    }

    dirty
}

fn update_toast_overlay(state: &mut LiveAppState, has_toasts: bool, toasts_dirty: bool) {
    if has_toasts {
        let current = std::mem::replace(&mut state.toast_overlay, ToastOverlay::Uncreated);
        state.toast_overlay = match current {
            ToastOverlay::Uncreated => {
                if let Some(app_h) = state.app_handle.get() {
                    let handle = app_h.overlay(move || {
                        let spec = OverlaySpec::new("gary-toasts", (320.0, 96.0), toast_view)
                            .edge(ScreenEdge::Top)
                            .align(Align::End)
                            .margin(44.0)
                            .inset(16.0)
                            .macos_level(27)
                            .options(OverlayOptions {
                                display: DisplayTarget::Primary,
                                input: OverlayInput::None,
                                keys: KeyPolicy::None,
                                prewarm: true,
                                ..OverlayOptions::default()
                            });
                        (spec, ToastOverlayState)
                    });
                    handle.show();
                    if toasts_dirty {
                        handle.update(|_, _| {});
                    }
                    ToastOverlay::Visible(handle)
                } else {
                    ToastOverlay::Uncreated
                }
            }
            ToastOverlay::Hidden(handle) => {
                handle.show();
                if toasts_dirty {
                    handle.update(|_, _| {});
                }
                ToastOverlay::Visible(handle)
            }
            ToastOverlay::Visible(handle) => {
                if toasts_dirty {
                    handle.update(|_, _| {});
                }
                ToastOverlay::Visible(handle)
            }
        };
    } else {
        let current = std::mem::replace(&mut state.toast_overlay, ToastOverlay::Uncreated);
        state.toast_overlay = match current {
            ToastOverlay::Visible(handle) => {
                handle.hide();
                ToastOverlay::Hidden(handle)
            }
            other => other,
        };
    }
}

/// Runs Gary's live native macOS Rune shell (`App::windowless().keep_running()`) in standalone mode.
pub fn run_live_shell(cfg: ShellDriverConfig) -> Result<ProcessExit, ShellDriverError> {
    run_live_shell_with_daemon(cfg, None)
}

/// Runs Gary's live native macOS Rune shell, optionally bridging live theme updates and bar insets
/// over `daemon_socket` (`garyd.sock`) with automatic standalone fallback when `garyd` is absent.
///
/// Acquires the exclusive `gary-socket` BEFORE booting `ShellDriver` so a duplicate `gary app`
/// instance never mutates desktop claims and immediately returns [`ShellDriverError::AlreadyRunning`].
pub fn run_live_shell_with_daemon(
    cfg: ShellDriverConfig,
    daemon_socket: Option<PathBuf>,
) -> Result<ProcessExit, ShellDriverError> {
    let platform_for_cleanup = Arc::clone(&cfg.platform);
    let socket_path = cfg.paths.socket_path.clone();
    let config_dir: PathBuf = cfg.paths.config_dir.clone();
    let palette_path = cfg.paths.palette_config();
    let insets_path = cfg.paths.insets_file();
    let display_rects: Arc<Vec<(DisplayId, Rect)>> = Arc::new(
        cfg.displays
            .iter()
            .map(|d| (d.id.clone(), d.frame))
            .collect(),
    );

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
    driver.borrow().set_command_wake(Arc::new(move || {
        if let Some(handle) = wake_for_cmd.get() {
            handle.wake();
        }
    }));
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

    let mut spec = AppSpec::without_init("Gary", (1.0, 1.0), live_root_view);
    spec.poll = Some(live_poll);

    let driver_for_init = Rc::clone(&driver);
    let exit_for_init = Arc::clone(&exit_slot);
    let scheduler_for_init = Arc::clone(&scheduler);
    let handle_for_init = Arc::clone(&app_handle_once);
    let bg_tx_for_init = bg_tx.clone();
    let displays_for_ptr = Arc::clone(&display_rects);
    let any_mounted_for_init = Arc::clone(&any_surface_mounted);
    let metric_handles_for_init = Rc::clone(&metric_handles);
    let daemon_bridge = match daemon_socket {
        Some(sock) => {
            let bg_tx_daemon = bg_tx.clone();
            let wake_daemon = Arc::clone(&app_handle_once);
            DaemonBridge::connect_or_standalone(&sock, Some(&palette_path), move |theme, _| {
                drop(bg_tx_daemon.send(BackgroundSignal::DaemonTheme(theme)));
                if let Some(h) = wake_daemon.get() {
                    h.wake();
                }
            })
        }
        None => DaemonBridge::standalone(driver.borrow().shell().theme().clone()),
    };

    let app = App::new_with(spec, move || {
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
            registered_shortcuts: BTreeMap::new(),
            media_keys: SyncState::InSync {
                applied: BTreeSet::new(),
            },
            toast_overlay: ToastOverlay::Uncreated,
            exit_slot: exit_for_init,
            displays_for_ptr,
            any_surface_mounted: any_mounted_for_init,
            pointer_monitor: PointerMonitor::Pending,
            metric_handles: metric_handles_for_init,
            insets_pub: insets::InsetsPublisher::new(insets_path, std::process::id()),
            daemon_bridge,
        }
    })
    .windowless()
    .keep_running();

    let handle = app.handle();
    drop(app_handle_once.set(handle.clone()));

    // Zero-idle-wake Condvar deadline scheduler: sleeps unbounded when no deadline is armed.
    let sched_bg = Arc::clone(&scheduler);
    let handle_bg = handle.clone();
    let bg_thread = std::thread::Builder::new()
        .name("gary-scheduler".to_owned())
        .spawn(move || {
            let Ok(mut guard) = sched_bg.state.lock() else {
                return;
            };
            let mut fired_deadline: Option<Instant> = None;
            loop {
                let next_wake = match &*guard {
                    SchedulerState::Shutdown => break,
                    SchedulerState::Running { next_wake } => *next_wake,
                };
                let now = monotonic_since(start_instant);
                match next_wake {
                    None => {
                        fired_deadline = None;
                        guard = match sched_bg.cvar.wait(guard) {
                            Ok(next_guard) => next_guard,
                            Err(_) => break,
                        };
                    }
                    Some(deadline) if deadline <= now => {
                        if fired_deadline != Some(deadline) {
                            fired_deadline = Some(deadline);
                            drop(guard);
                            handle_bg.wake();
                            guard = match sched_bg.state.lock() {
                                Ok(next_guard) => next_guard,
                                Err(_) => break,
                            };
                        } else {
                            guard = match sched_bg.cvar.wait(guard) {
                                Ok(next_guard) => next_guard,
                                Err(_) => break,
                            };
                        }
                    }
                    Some(deadline) => {
                        fired_deadline = None;
                        let wait_ns = deadline.as_nanos().saturating_sub(now.as_nanos());
                        guard = match sched_bg
                            .cvar
                            .wait_timeout(guard, Duration::from_nanos(wait_ns))
                        {
                            Ok((next_guard, _)) => next_guard,
                            Err(_) => break,
                        };
                    }
                }
            }
        });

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

    drop(platform_for_cleanup.set_hyperkey(None));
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
    driver.borrow_mut().flush_storage_logging();

    let code = exit_slot
        .lock()
        .ok()
        .and_then(|g| *g)
        .unwrap_or(ProcessExit::Ok);
    Ok(code)
}
