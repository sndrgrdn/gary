//! Live Rune native windowing runtime (`App::windowless().keep_running()`, multi-display notched
//! bar overlays, dynamic plugin surface overlays, toast overlay, zero-idle-wake `Condvar` +
//! `AppHandle::wake()` scheduler, desktop pointer menu-bar reveal, and FS config watcher).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gary_core::Event;
use gary_protocol::ProcessExit;
use gary_socket::SocketError;
use gary_types::{
    BarBackground, DisplayId, Instant, Rect, SlotKey, SurfaceLayer, SurfaceName, WallTime,
};
use rune::{
    Align, App, AppHandle, AppSpec, Cx, DisplayTarget, El, KeyPolicy, NativeDisplayId,
    OverlayHandle, OverlayInput, OverlayOptions, OverlayPlacement, OverlaySpec, ScreenEdge, Tx,
    WindowBackdrop,
};

use crate::driver::{
    IpcInbox, OverlayCommand, OverlaySurfaceMetrics, ShellDriver, ShellDriverConfig,
    ShellDriverError, start_ipc_server_with_wake,
};

const NO_WAKE_DEADLINE: u64 = u64::MAX;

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

/// Shared deadline + shutdown state for the zero-idle-wake background scheduler thread.
struct SchedulerState {
    next_wake_ns: u64,
    shutdown: bool,
}

struct SchedulerSignal {
    state: Mutex<SchedulerState>,
    cvar: Condvar,
}

impl SchedulerSignal {
    fn new(initial_wake_ns: u64) -> Self {
        Self {
            state: Mutex::new(SchedulerState {
                next_wake_ns: initial_wake_ns,
                shutdown: false,
            }),
            cvar: Condvar::new(),
        }
    }

    fn set_deadline(&self, deadline_ns: u64) {
        if let Ok(mut st) = self.state.lock()
            && st.next_wake_ns != deadline_ns
        {
            st.next_wake_ns = deadline_ns;
            self.cvar.notify_one();
        }
    }

    fn shutdown(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.shutdown = true;
            self.cvar.notify_one();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SurfaceOverlayKey {
    slot: SlotKey,
    surface: SurfaceName,
    display: DisplayId,
}

struct BarOverlayState {
    display_index: usize,
}

struct SurfaceOverlayState {
    slot: SlotKey,
    surface: SurfaceName,
    bg_tx: mpsc::Sender<BackgroundSignal>,
}

struct ToastOverlayState;

enum BackgroundSignal {
    ConfigChanged,
    PointerNearTop {
        display_id: DisplayId,
        near_top: bool,
    },
    OutsidePress,
}

struct LiveAppState {
    driver: Rc<RefCell<ShellDriver>>,
    inbox: IpcInbox,
    bg_tx: mpsc::Sender<BackgroundSignal>,
    bg_rx: mpsc::Receiver<BackgroundSignal>,
    app_handle: Arc<OnceLock<AppHandle<Self>>>,
    start_instant: std::time::Instant,
    scheduler: Arc<SchedulerSignal>,
    bar_overlays: BTreeMap<DisplayId, OverlayHandle<BarOverlayState>>,
    surface_overlays: BTreeMap<SurfaceOverlayKey, OverlayHandle<SurfaceOverlayState>>,
    toast_overlay: Option<OverlayHandle<ToastOverlayState>>,
    toasts_visible: bool,
    exit_slot: Arc<Mutex<Option<ProcessExit>>>,
    _pointer_sub: Option<Box<dyn std::any::Any>>,
}

/// Samples current wall-clock time at the OS event-loop boundary.
#[must_use]
pub fn now_wall() -> WallTime {
    #[expect(
        clippy::disallowed_methods,
        reason = "live runtime samples wall clock at the OS event-loop boundary"
    )]
    let micros = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros().min(i64::MAX as u128) as i64)
        .unwrap_or(0);
    WallTime::from_micros(micros)
}

/// Computes deterministic monotonic [`Instant`] relative to `origin`.
#[must_use]
pub fn monotonic_since(origin: std::time::Instant) -> Instant {
    let ns = origin.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
    Instant::from_nanos(ns)
}

fn display_target_for(display: &DisplayId) -> DisplayTarget {
    display
        .as_str()
        .strip_prefix("cg-")
        .and_then(|num| num.parse::<u32>().ok())
        .map_or(DisplayTarget::Primary, |id| {
            DisplayTarget::Native(NativeDisplayId::MacOS(id))
        })
}

fn bar_view(state: &BarOverlayState, cx: &mut Cx<BarOverlayState>) -> El {
    with_ui_driver(|drv| drv.render_bar(state.display_index, cx)).unwrap_or_else(rune::el)
}

fn surface_view(state: &SurfaceOverlayState, cx: &mut Cx<SurfaceOverlayState>) -> El {
    with_ui_driver(|drv| drv.render_surface(&state.slot, state.surface.as_str(), cx))
        .unwrap_or_else(rune::el)
}

fn on_surface_outside_press(
    state: &mut SurfaceOverlayState,
    _button: rune::PointerButton,
    _tx: &mut Tx,
) {
    drop(state.bg_tx.send(BackgroundSignal::OutsidePress));
}

fn toast_view(_state: &ToastOverlayState, cx: &mut Cx<ToastOverlayState>) -> El {
    with_ui_driver(|drv| drv.render_toasts(cx)).unwrap_or_else(rune::el)
}

fn live_root_view(_state: &LiveAppState, _cx: &mut Cx<LiveAppState>) -> El {
    rune::el()
}

fn live_poll(state: &mut LiveAppState, now_secs: f64, tx: &mut Tx) -> bool {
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
                drv.dispatch(
                    now,
                    wall,
                    Event::ClickOutside {
                        at: gary_types::Point::ZERO,
                    },
                );
                dirty = true;
            }
        }
    }

    let mut metrics = Vec::with_capacity(state.bar_overlays.len() + state.surface_overlays.len());
    for handle in state.bar_overlays.values() {
        let st = handle.surface_stats();
        metrics.push(OverlaySurfaceMetrics {
            name: st.name,
            redraws: st.totals.redraws,
            presents: st.totals.presents,
            presents_per_sec: st.per_second.presents,
            skipped: st.totals.skipped,
            occluded: st.totals.occluded,
        });
    }
    for handle in state.surface_overlays.values() {
        let st = handle.surface_stats();
        metrics.push(OverlaySurfaceMetrics {
            name: st.name,
            redraws: st.totals.redraws,
            presents: st.totals.presents,
            presents_per_sec: st.per_second.presents,
            skipped: st.totals.skipped,
            occluded: st.totals.occluded,
        });
    }
    state.driver.borrow_mut().set_overlay_metrics(metrics);

    let (overlay_cmds, dirty_flags, has_toasts, exited, next_wake) = {
        let mut drv = state.driver.borrow_mut();
        let ipc_count = drv.drain_ipc(&state.inbox, now, wall);
        let timer_count = drv.fire_due_timers(now, wall);
        let feed_count = drv.tick_feeds(now, wall);
        let vm_dirty = drv.poll_vms(now_secs, tx);
        dirty |= ipc_count > 0 || timer_count > 0 || feed_count > 0 || vm_dirty;
        let cmds = drv.drain_overlay_commands();
        let flags = drv.take_dirty_overlays();
        let has_toasts = !drv.toasts().is_empty();
        let exited = drv.exited();
        let next_wake = drv
            .next_wake_deadline()
            .map_or(NO_WAKE_DEADLINE, Instant::as_nanos);
        (cmds, flags, has_toasts, exited, next_wake)
    };

    state.scheduler.set_deadline(next_wake);

    for cmd in overlay_cmds {
        apply_overlay_command(state, cmd);
        dirty = true;
    }

    // Update toast overlay ONLY when toast queue actually mutated (zero idle toast redraws!).
    if has_toasts {
        if state.toast_overlay.is_none()
            && let Some(app_h) = state.app_handle.get()
        {
            let h = app_h.overlay(move || {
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
            state.toast_overlay = Some(h);
        }
        if let Some(ref handle) = state.toast_overlay {
            if !state.toasts_visible {
                handle.show();
                state.toasts_visible = true;
            }
            if dirty_flags.toasts_dirty {
                handle.update(|_, _| {});
            }
        }
    } else if state.toasts_visible
        && let Some(ref handle) = state.toast_overlay
    {
        handle.hide();
        state.toasts_visible = false;
    }

    // Update ONLY overlays that actually changed (eliminates broadcast redraw storms!).
    if dirty_flags.bar_dirty {
        for handle in state.bar_overlays.values() {
            handle.update(|_, _| {});
        }
    }
    if !dirty_flags.dirty_surfaces.is_empty() {
        for (key, handle) in &state.surface_overlays {
            if dirty_flags.dirty_surfaces.contains(&key.slot) {
                handle.update(|_, _| {});
            }
        }
    }

    if let Some(code) = exited {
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

fn apply_overlay_command(state: &mut LiveAppState, cmd: OverlayCommand) {
    let Some(app_h) = state.app_handle.get().cloned() else {
        return;
    };
    match cmd {
        OverlayCommand::SyncBuiltinBar {
            enabled,
            displays,
            background,
        } => {
            if !enabled {
                for handle in state.bar_overlays.values() {
                    handle.hide();
                }
                return;
            }
            let (bar_height, notch_level, display_widths): (f32, isize, BTreeMap<DisplayId, f32>) = {
                let drv = state.driver.borrow();
                let h = drv.shell().theme().bar.height as f32;
                let lvl = drv.platform().window_level(SurfaceLayer::Notch);
                let widths = drv
                    .shell()
                    .surfaces()
                    .displays()
                    .iter()
                    .map(|d| (d.id.clone(), d.frame.size.width as f32))
                    .collect();
                (h, lvl, widths)
            };

            let backdrop = match background {
                BarBackground::Glassy | BarBackground::Solid | BarBackground::None => {
                    WindowBackdrop::None
                }
            };

            let stale: Vec<DisplayId> = state
                .bar_overlays
                .keys()
                .filter(|id| !displays.contains(id))
                .cloned()
                .collect();
            for id in stale {
                if let Some(h) = state.bar_overlays.remove(&id) {
                    h.close();
                }
            }

            for (idx, disp_id) in displays.iter().enumerate() {
                let width = display_widths
                    .get(disp_id)
                    .copied()
                    .unwrap_or(1440.0)
                    .max(320.0);
                if let Some(existing) = state.bar_overlays.get(disp_id) {
                    existing.resize((width, bar_height));
                    existing.set_window_backdrop(backdrop);
                    existing.show();
                } else {
                    let target = display_target_for(disp_id);
                    let handle = app_h.overlay(move || {
                        let spec = OverlaySpec::new("gary-bar", (width, bar_height), bar_view)
                            .edge(ScreenEdge::Top)
                            .align(Align::Center)
                            .margin(0.0)
                            .interactive(true)
                            .macos_level(notch_level)
                            .window_backdrop(backdrop)
                            .options(OverlayOptions {
                                display: target,
                                input: OverlayInput::All,
                                keys: KeyPolicy::None,
                                prewarm: true,
                                ..OverlayOptions::default()
                            });
                        (spec, BarOverlayState { display_index: idx })
                    });
                    handle.show();
                    state.bar_overlays.insert(disp_id.clone(), handle);
                }
            }
        }
        OverlayCommand::SetBarOverlayReveal { display, aside } => {
            if let Some(handle) = state.bar_overlays.get(&display) {
                let level = if aside {
                    23
                } else {
                    state
                        .driver
                        .borrow()
                        .platform()
                        .window_level(SurfaceLayer::Notch)
                };
                handle.set_macos_level(level);
            }
        }
        OverlayCommand::MountSurface {
            slot,
            surface,
            display,
            layer,
            focusable,
            rect,
        } => {
            let key = SurfaceOverlayKey {
                slot: slot.clone(),
                surface: surface.clone(),
                display: display.clone(),
            };
            let level = state.driver.borrow().platform().window_level(layer);
            let placement = rect_to_placement(rect);
            if let Some(existing) = state.surface_overlays.get(&key) {
                existing.set_placement(Some(placement));
                existing.resize((
                    rect.size.width.max(1.0) as f32,
                    rect.size.height.max(1.0) as f32,
                ));
                existing.set_macos_level(level);
                existing.show();
                if focusable {
                    existing.request_keys();
                }
            } else {
                let target = display_target_for(&display);
                let bg_tx = state.bg_tx.clone();
                let handle = app_h.overlay(move || {
                    let mut spec = OverlaySpec::new(
                        "gary-surface",
                        (
                            rect.size.width.max(1.0) as f32,
                            rect.size.height.max(1.0) as f32,
                        ),
                        surface_view,
                    )
                    .interactive(true)
                    .macos_level(level)
                    .options(OverlayOptions {
                        display: target,
                        placement: Some(placement),
                        input: OverlayInput::All,
                        keys: if focusable {
                            KeyPolicy::OnDemand
                        } else {
                            KeyPolicy::None
                        },
                        prewarm: true,
                        ..OverlayOptions::default()
                    });
                    if focusable {
                        spec.on_outside_press = Some(on_surface_outside_press);
                    }
                    (
                        spec,
                        SurfaceOverlayState {
                            slot,
                            surface,
                            bg_tx,
                        },
                    )
                });
                handle.show();
                if focusable {
                    handle.request_keys();
                }
                state.surface_overlays.insert(key, handle);
            }
        }
        OverlayCommand::ParkSurface {
            slot,
            surface,
            display,
        } => {
            let key = SurfaceOverlayKey {
                slot,
                surface,
                display,
            };
            if let Some(handle) = state.surface_overlays.get(&key) {
                handle.hide();
            }
        }
        OverlayCommand::UnmountSurface {
            slot,
            surface,
            display,
        } => {
            let key = SurfaceOverlayKey {
                slot,
                surface,
                display,
            };
            if let Some(handle) = state.surface_overlays.remove(&key) {
                handle.close();
            }
        }
    }
}

fn rect_to_placement(rect: Rect) -> OverlayPlacement {
    OverlayPlacement::Rect {
        x: rect.origin.x as f32,
        y: rect.origin.y as f32,
        width: rect.size.width.max(1.0) as f32,
        height: rect.size.height.max(1.0) as f32,
    }
}

fn config_dir_fingerprint(dir: &Path) -> u64 {
    let mut hash: u64 = 14_695_981_039_346_656_037;
    let watch_files = [
        dir.join("shell.json"),
        dir.join("theme.json"),
        dir.join("palette.toml"),
        dir.join("plugins"),
    ];
    for path in watch_files {
        if let Ok(meta) = fs::metadata(&path)
            && let Ok(mtime) = meta.modified()
            && let Ok(dur) = mtime.duration_since(UNIX_EPOCH)
        {
            hash ^= dur.as_nanos() as u64;
            hash = hash.wrapping_mul(1_099_511_628_211);
        }
    }
    hash
}

/// Runs Gary's live native macOS Rune shell (`App::windowless().keep_running()`).
///
/// Acquires the exclusive `gary-socket` BEFORE booting `ShellDriver` so a duplicate `gary app`
/// instance never mutates desktop claims and immediately returns [`ShellDriverError::AlreadyRunning`].
pub fn run_live_shell(cfg: ShellDriverConfig) -> Result<ProcessExit, ShellDriverError> {
    let socket_path = cfg.paths.socket_path.clone();
    let config_dir: PathBuf = cfg.paths.config_dir.clone();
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
    let initial_wake = driver
        .borrow()
        .next_wake_deadline()
        .map_or(NO_WAKE_DEADLINE, Instant::as_nanos);

    let exit_slot: Arc<Mutex<Option<ProcessExit>>> = Arc::new(Mutex::new(None));
    let scheduler = Arc::new(SchedulerSignal::new(initial_wake));
    #[expect(
        clippy::disallowed_methods,
        reason = "live runtime driver anchors monotonic clock at startup"
    )]
    let start_instant = std::time::Instant::now();

    let (bg_tx, bg_rx) = mpsc::channel::<BackgroundSignal>();

    let mut spec = AppSpec::without_init("Gary", (1.0, 1.0), live_root_view);
    spec.poll = Some(live_poll);

    let driver_for_init = Rc::clone(&driver);
    let exit_for_init = Arc::clone(&exit_slot);
    let scheduler_for_init = Arc::clone(&scheduler);
    let handle_for_init = Arc::clone(&app_handle_once);
    let bg_tx_for_init = bg_tx.clone();
    let displays_for_ptr = Arc::clone(&display_rects);

    let app = App::new_with(spec, move || {
        UI_DRIVER.with(|slot| {
            *slot.borrow_mut() = Some(Rc::clone(&driver_for_init));
        });

        let pointer_sub = handle_for_init.get().and_then(|handle| {
            let bg_tx_ptr = bg_tx_for_init.clone();
            let wake_ptr = handle.clone();
            let last_near_display: Arc<Mutex<Option<DisplayId>>> = Arc::new(Mutex::new(None));
            handle
                .observe_desktop_pointer(move |ev| {
                    let (px, py) = (f64::from(ev.position().0), f64::from(ev.position().1));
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
                })
                .ok()
                .map(|s| Box::new(s) as Box<dyn std::any::Any>)
        });

        LiveAppState {
            driver: driver_for_init,
            inbox,
            bg_tx: bg_tx_for_init,
            bg_rx,
            app_handle: handle_for_init,
            start_instant,
            scheduler: scheduler_for_init,
            bar_overlays: BTreeMap::new(),
            surface_overlays: BTreeMap::new(),
            toast_overlay: None,
            toasts_visible: false,
            exit_slot: exit_for_init,
            _pointer_sub: pointer_sub,
        }
    })
    .windowless()
    .keep_running();

    let handle = app.handle();
    drop(app_handle_once.set(handle.clone()));

    // Zero-idle-wake Condvar scheduler: wakes Rune ONLY when a scheduled deadline expires or
    // config files actually changed (never spins at 200 Hz, never wakes when idle!).
    let sched_bg = Arc::clone(&scheduler);
    let handle_bg = handle.clone();
    let bg_thread = std::thread::Builder::new()
        .name("gary-scheduler".to_owned())
        .spawn(move || {
            let mut last_fp = config_dir_fingerprint(&config_dir);
            let mut fired_deadline = NO_WAKE_DEADLINE;
            let Ok(mut guard) = sched_bg.state.lock() else {
                return;
            };
            while !guard.shutdown {
                let deadline_ns = guard.next_wake_ns;
                let wait_for = if deadline_ns == NO_WAKE_DEADLINE || deadline_ns == fired_deadline {
                    Duration::from_secs(2)
                } else {
                    let now_ns = monotonic_since(start_instant).as_nanos();
                    if deadline_ns <= now_ns {
                        fired_deadline = deadline_ns;
                        handle_bg.wake();
                        Duration::from_secs(2)
                    } else {
                        Duration::from_nanos(deadline_ns.saturating_sub(now_ns))
                            .min(Duration::from_secs(2))
                    }
                };

                let Ok((next_guard, _timeout)) = sched_bg.cvar.wait_timeout(guard, wait_for) else {
                    break;
                };
                guard = next_guard;
                if guard.shutdown {
                    break;
                }

                let mut should_wake = false;
                let fp = config_dir_fingerprint(&config_dir);
                if fp != last_fp {
                    last_fp = fp;
                    drop(bg_tx.send(BackgroundSignal::ConfigChanged));
                    should_wake = true;
                }

                let cur_deadline = guard.next_wake_ns;
                if cur_deadline != NO_WAKE_DEADLINE && cur_deadline != fired_deadline {
                    let now_ns = monotonic_since(start_instant).as_nanos();
                    if cur_deadline <= now_ns {
                        fired_deadline = cur_deadline;
                        should_wake = true;
                    }
                }
                if should_wake {
                    handle_bg.wake();
                }
            }
        });

    handle.wake();
    app.run();

    UI_DRIVER.with(|slot| {
        *slot.borrow_mut() = None;
    });
    scheduler.shutdown();
    if let Ok(th) = bg_thread {
        drop(th.join());
    }

    let code = exit_slot
        .lock()
        .ok()
        .and_then(|g| *g)
        .unwrap_or(ProcessExit::Ok);
    Ok(code)
}
