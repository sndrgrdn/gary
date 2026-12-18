//! Live Rune native windowing runtime (`App::windowless().keep_running()`, multi-display notched
//! bar overlays, dynamic plugin surface overlays, toast overlay, zero-idle-poll `AppHandle::wake()`,
//! desktop pointer menu-bar reveal, and FS config watcher).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gary_core::Event;
use gary_protocol::ProcessExit;
use gary_types::{
    BarBackground, DisplayId, Instant, Rect, SlotKey, SurfaceLayer, SurfaceName, WallTime,
};
use rune::{
    Align, App, AppHandle, AppSpec, Cx, DisplayTarget, El, KeyPolicy, NativeDisplayId,
    OverlayHandle, OverlayInput, OverlayOptions, OverlayPlacement, OverlaySpec, ScreenEdge, Tx,
    WindowBackdrop,
};

use crate::driver::{
    IpcInbox, OverlayCommand, ShellDriver, ShellDriverConfig, ShellDriverError,
    start_ipc_server_with_wake,
};

/// Sentinel in `next_wake_ns` meaning no timer or active topic feed is currently scheduled.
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

/// Overlay identity key for mounted plugin surfaces.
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
}

struct ToastOverlayState;

enum BackgroundSignal {
    ConfigChanged,
    PointerNearTop {
        display_index: usize,
        near_top: bool,
    },
}

struct LiveAppState {
    driver: Rc<RefCell<ShellDriver>>,
    inbox: IpcInbox,
    bg_rx: mpsc::Receiver<BackgroundSignal>,
    app_handle: AppHandle<Self>,
    start_instant: std::time::Instant,
    next_wake_ns: Arc<AtomicU64>,
    bar_overlays: BTreeMap<DisplayId, OverlayHandle<BarOverlayState>>,
    surface_overlays: BTreeMap<SurfaceOverlayKey, OverlayHandle<SurfaceOverlayState>>,
    toast_overlay: Option<OverlayHandle<ToastOverlayState>>,
    toasts_visible: bool,
    exit_slot: Arc<Mutex<Option<ProcessExit>>>,
    shutdown_flag: Arc<AtomicBool>,
    _pointer_sub: Option<Box<dyn std::any::Any>>,
}

fn now_wall() -> WallTime {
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

fn monotonic_since(origin: std::time::Instant) -> Instant {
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
                display_index,
                near_top,
            } => {
                if let Some(disp) = drv
                    .shell()
                    .surfaces()
                    .displays()
                    .get(display_index)
                    .cloned()
                {
                    let ev = if near_top {
                        Event::TopEdgeEntered {
                            display: disp.id,
                            native_menu_bar_shown: true,
                        }
                    } else {
                        Event::MenuBarRevealSampled {
                            display: disp.id,
                            pointer_in_band: false,
                            native_menu_bar_revealed: false,
                        }
                    };
                    drv.dispatch(now, wall, ev);
                    dirty = true;
                }
            }
        }
    }

    let (overlay_cmds, has_toasts, exited, next_wake) = {
        let mut drv = state.driver.borrow_mut();
        let ipc_count = drv.drain_ipc(&state.inbox, now, wall);
        let timer_count = drv.fire_due_timers(now, wall);
        let feed_count = drv.tick_feeds(now, wall);
        let vm_dirty = drv.poll_vms(now_secs, tx);
        dirty |= ipc_count > 0 || timer_count > 0 || feed_count > 0 || vm_dirty;
        let cmds = drv.drain_overlay_commands();
        let has_toasts = !drv.toasts().is_empty();
        let exited = drv.exited();
        let next_wake = drv
            .next_wake_deadline()
            .map_or(NO_WAKE_DEADLINE, Instant::as_nanos);
        (cmds, has_toasts, exited, next_wake)
    };

    state.next_wake_ns.store(next_wake, Ordering::Release);

    for cmd in overlay_cmds {
        apply_overlay_command(state, cmd);
        dirty = true;
    }

    if has_toasts {
        let handle = state.toast_overlay.get_or_insert_with(|| {
            state.app_handle.overlay(move || {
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
            })
        });
        if !state.toasts_visible {
            handle.show();
            state.toasts_visible = true;
        }
        handle.update(|_, _| {});
    } else if state.toasts_visible
        && let Some(ref handle) = state.toast_overlay
    {
        handle.hide();
        state.toasts_visible = false;
    }

    if dirty {
        for handle in state.bar_overlays.values() {
            handle.update(|_, _| {});
        }
        for handle in state.surface_overlays.values() {
            handle.update(|_, _| {});
        }
    }

    if let Some(code) = exited {
        if let Ok(mut slot) = state.exit_slot.lock() {
            *slot = Some(code);
        }
        state.shutdown_flag.store(true, Ordering::Release);
        state.app_handle.quit();
    }

    dirty
}

fn apply_overlay_command(state: &mut LiveAppState, cmd: OverlayCommand) {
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
                    let handle = state.app_handle.overlay(move || {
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
                let handle = state.app_handle.overlay(move || {
                    let spec = OverlaySpec::new(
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
                    (spec, SurfaceOverlayState { slot, surface })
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

/// Computes a lightweight mtime fingerprint of Gary's config directory for hot-reload detection.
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
/// This blocks on the main thread until `gary quit` or an OS termination signal arrives.
/// Never call this from hermetic tests.
pub fn run_live_shell(cfg: ShellDriverConfig) -> Result<ProcessExit, ShellDriverError> {
    let socket_path = cfg.paths.socket_path.clone();
    let config_dir: PathBuf = cfg.paths.config_dir.clone();
    let driver = Rc::new(RefCell::new(ShellDriver::boot(cfg)?));
    let initial_wake = driver
        .borrow()
        .next_wake_deadline()
        .map_or(NO_WAKE_DEADLINE, Instant::as_nanos);

    let exit_slot: Arc<Mutex<Option<ProcessExit>>> = Arc::new(Mutex::new(None));
    let shutdown_flag = Arc::new(AtomicBool::new(false));
    let next_wake_ns = Arc::new(AtomicU64::new(initial_wake));
    #[expect(
        clippy::disallowed_methods,
        reason = "live runtime driver anchors monotonic clock at startup"
    )]
    let start_instant = std::time::Instant::now();

    let (bg_tx, bg_rx) = mpsc::channel::<BackgroundSignal>();
    let wake_slot: Arc<Mutex<Option<AppHandle<LiveAppState>>>> = Arc::new(Mutex::new(None));

    // Exclusive `gary-socket` IPC server that immediately wakes Rune's event loop on every request.
    let wake_for_ipc = Arc::clone(&wake_slot);
    let (_ipc_server, inbox) = start_ipc_server_with_wake(socket_path, move || {
        if let Ok(guard) = wake_for_ipc.lock()
            && let Some(ref handle) = *guard
        {
            handle.wake();
        }
    })
    .map_err(|e| ShellDriverError::Config(format!("IPC server failed: {e}")))?;

    let mut spec = AppSpec::without_init("Gary", (1.0, 1.0), live_root_view);
    spec.poll = Some(live_poll);

    let driver_for_init = Rc::clone(&driver);
    let exit_for_init = Arc::clone(&exit_slot);
    let shutdown_for_init = Arc::clone(&shutdown_flag);
    let wake_for_init = Arc::clone(&wake_slot);
    let next_wake_for_init = Arc::clone(&next_wake_ns);
    let bg_tx_ptr = bg_tx.clone();

    let app_handle_holder: Arc<Mutex<Option<AppHandle<LiveAppState>>>> = Arc::new(Mutex::new(None));
    let holder_for_init = Arc::clone(&app_handle_holder);

    let app = App::new_with(spec, move || {
        UI_DRIVER.with(|slot| {
            *slot.borrow_mut() = Some(Rc::clone(&driver_for_init));
        });

        let handle = holder_for_init
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_else(unreachable_handle);

        let wake_ptr = handle.clone();
        let was_near_top = Arc::new(AtomicBool::new(false));
        let pointer_sub = handle
            .observe_desktop_pointer(move |ev| {
                let near = ev.position().1 <= 1.0;
                let prev = was_near_top.swap(near, Ordering::AcqRel);
                if near != prev {
                    drop(bg_tx_ptr.send(BackgroundSignal::PointerNearTop {
                        display_index: 0,
                        near_top: near,
                    }));
                    wake_ptr.wake();
                }
            })
            .ok()
            .map(|s| Box::new(s) as Box<dyn std::any::Any>);

        if let Ok(mut g) = wake_for_init.lock() {
            *g = Some(handle.clone());
        }

        LiveAppState {
            driver: driver_for_init,
            inbox,
            bg_rx,
            app_handle: handle,
            start_instant,
            next_wake_ns: next_wake_for_init,
            bar_overlays: BTreeMap::new(),
            surface_overlays: BTreeMap::new(),
            toast_overlay: None,
            toasts_visible: false,
            exit_slot: exit_for_init,
            shutdown_flag: shutdown_for_init,
            _pointer_sub: pointer_sub,
        }
    })
    .windowless()
    .keep_running();

    let handle = app.handle();
    if let Ok(mut g) = app_handle_holder.lock() {
        *g = Some(handle.clone());
    }
    if let Ok(mut g) = wake_slot.lock() {
        *g = Some(handle.clone());
    }

    // Background scheduler thread: wakes Rune strictly on timer/feed deadlines or config file mtime
    // changes (lock-free atomic deadline read, zero busy-wait).
    let stop_bg = Arc::clone(&shutdown_flag);
    let wake_ns_bg = Arc::clone(&next_wake_ns);
    let handle_bg = handle.clone();
    let _bg_thread = std::thread::Builder::new()
        .name("gary-scheduler".to_owned())
        .spawn(move || {
            let mut last_fp = config_dir_fingerprint(&config_dir);
            #[expect(clippy::disallowed_methods, reason = "live scheduler thread paces config polling against monotonic clock")]
            let mut last_cfg_check = std::time::Instant::now();
            while !stop_bg.load(Ordering::Acquire) {
                let deadline_ns = wake_ns_bg.load(Ordering::Acquire);
                let sleep_for = if deadline_ns == NO_WAKE_DEADLINE {
                    Duration::from_millis(500)
                } else {
                    let now_ns = monotonic_since(start_instant).as_nanos();
                    if deadline_ns <= now_ns {
                        Duration::from_millis(5)
                    } else {
                        Duration::from_nanos(deadline_ns.saturating_sub(now_ns))
                            .min(Duration::from_millis(500))
                    }
                };

                #[expect(clippy::disallowed_methods, reason = "live background scheduler sleeps until the next timer/feed deadline")]
                std::thread::sleep(sleep_for);
                if stop_bg.load(Ordering::Acquire) {
                    break;
                }

                if last_cfg_check.elapsed() >= Duration::from_secs(1) {
                    #[expect(clippy::disallowed_methods, reason = "live scheduler thread paces config polling against monotonic clock")]
                    {
                        last_cfg_check = std::time::Instant::now();
                    }
                    let fp = config_dir_fingerprint(&config_dir);
                    if fp != last_fp {
                        last_fp = fp;
                        drop(bg_tx.send(BackgroundSignal::ConfigChanged));
                    }
                }
                handle_bg.wake();
            }
        });

    handle.wake();
    app.run();

    UI_DRIVER.with(|slot| {
        *slot.borrow_mut() = None;
    });
    shutdown_flag.store(true, Ordering::Release);

    let code = exit_slot
        .lock()
        .ok()
        .and_then(|g| *g)
        .unwrap_or(ProcessExit::Ok);
    Ok(code)
}

#[expect(
    clippy::panic,
    reason = "app_handle_holder is always populated synchronously before App::run invokes init"
)]
fn unreachable_handle() -> AppHandle<LiveAppState> {
    panic!("AppHandle was not populated before App::run")
}
