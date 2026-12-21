//! UI-thread bridge allowing attached overlays (such as the launcher) to subscribe to live
//! daemon actions and theme changes, read shell context, and invoke shell host controls.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};

use gary_config::{GaryPaths, Theme};
use gary_types::{AwakeMode, DisplayId, Platform, PluginId, Rect};
use rune::AppHandle;

use crate::driver::ShellDriver;

use super::LiveAppState;

pub(super) enum BackgroundSignal {
    ConfigChanged,
    DaemonTheme {
        theme: Theme,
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
type ThemeCallback = Rc<dyn Fn(&Theme)>;
type DesktopClickCallback = Rc<dyn Fn(f64, f64)>;

#[derive(Clone, Default)]
pub(super) struct BridgeCallbacks {
    action: Rc<RefCell<Option<ActionCallback>>>,
    theme: Rc<RefCell<Option<ThemeCallback>>>,
    desktop_click: Rc<RefCell<Option<DesktopClickCallback>>>,
}

impl BridgeCallbacks {
    pub(super) fn emit_action(&self, action: &str) {
        if let Some(cb) = self.action.borrow().clone() {
            cb(action);
        }
    }

    pub(super) fn emit_theme(&self, theme: &Theme) {
        if let Some(cb) = self.theme.borrow().clone() {
            cb(theme);
        }
    }

    pub(super) fn emit_desktop_click(&self, x: f64, y: f64) {
        if let Some(cb) = self.desktop_click.borrow().clone() {
            cb(x, y);
        }
    }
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
    desktop_click_active: Arc<AtomicBool>,
    callbacks: BridgeCallbacks,
}

impl LiveShellBridge {
    #[expect(
        clippy::too_many_arguments,
        reason = "bridge holds direct handles to live shell runtime state"
    )]
    pub(super) fn new(
        driver: Rc<RefCell<ShellDriver>>,
        platform: Arc<dyn Platform>,
        paths: GaryPaths,
        bg_tx: mpsc::Sender<BackgroundSignal>,
        app_handle: Arc<OnceLock<AppHandle<LiveAppState>>>,
        displays_for_ptr: Arc<[(DisplayId, Rect)]>,
        last_pointer: Arc<Mutex<Option<(f64, f64)>>>,
        desktop_click_active: Arc<AtomicBool>,
        callbacks: BridgeCallbacks,
    ) -> Self {
        Self {
            driver,
            platform,
            paths,
            bg_tx,
            app_handle,
            displays_for_ptr,
            last_pointer,
            desktop_click_active,
            callbacks,
        }
    }

    /// Registers a UI-thread callback invoked for every `BusMessage::Action` delivered by `garyd`.
    pub fn on_action(&self, cb: impl Fn(&str) + 'static) {
        *self.callbacks.action.borrow_mut() = Some(Rc::new(cb));
    }

    /// Registers a UI-thread callback invoked after the live shell applies a theme change.
    pub fn on_theme(&self, cb: impl Fn(&Theme) + 'static) {
        *self.callbacks.theme.borrow_mut() = Some(Rc::new(cb));
    }

    /// Registers a UI-thread callback invoked for desktop pointer-down events while
    /// [`Self::set_desktop_click_active`] or any shell surface is active.
    pub fn on_desktop_click(&self, cb: impl Fn(f64, f64) + 'static) {
        *self.callbacks.desktop_click.borrow_mut() = Some(Rc::new(cb));
    }

    /// Enables or disables forwarding desktop pointer-down events to [`Self::on_desktop_click`]
    /// even when no shell plugin surface is mounted.
    pub fn set_desktop_click_active(&self, active: bool) {
        self.desktop_click_active.store(active, Ordering::Relaxed);
    }

    /// Returns the currently active shell [`Theme`].
    #[must_use]
    pub fn theme(&self) -> Theme {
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
