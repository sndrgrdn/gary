//! UI-thread bridge allowing attached overlays (such as the launcher) to subscribe to live
//! daemon actions and theme changes, read shell context, and invoke shell host controls.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, mpsc};

use gary_config::{GaryPaths, Theme};
use gary_types::{
    AudioDeviceState, AwakeMode, DisplayId, EqualizerSummary, Platform, PluginId, Rect,
};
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
    EqSummaryChanged(EqualizerSummary),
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
type AudioOutputCallback = Rc<dyn Fn(Option<AudioDeviceState>)>;

#[derive(Clone, Default)]
pub(super) struct BridgeCallbacks {
    actions: Rc<RefCell<Vec<ActionCallback>>>,
    themes: Rc<RefCell<Vec<ThemeCallback>>>,
    desktop_clicks: Rc<RefCell<Vec<DesktopClickCallback>>>,
    audio_outputs: Rc<RefCell<Vec<AudioOutputCallback>>>,
}

impl BridgeCallbacks {
    pub(super) fn emit_action(&self, action: &str) {
        let listeners = self.actions.borrow().clone();
        for cb in listeners {
            cb(action);
        }
    }

    pub(super) fn emit_theme(&self, theme: &Theme) {
        let listeners = self.themes.borrow().clone();
        for cb in listeners {
            cb(theme);
        }
    }

    pub(super) fn emit_desktop_click(&self, x: f64, y: f64) {
        let listeners = self.desktop_clicks.borrow().clone();
        for cb in listeners {
            cb(x, y);
        }
    }

    pub(super) fn emit_audio_output(&self, output: Option<AudioDeviceState>) {
        let listeners = self.audio_outputs.borrow().clone();
        for cb in listeners {
            cb(output.clone());
        }
    }
}

/// Lock-free atomic `(x, y)` pointer slot storing `f64::to_bits()`.
#[derive(Default)]
pub(super) struct AtomicPointer {
    seq: AtomicU64,
    x_bits: AtomicU64,
    y_bits: AtomicU64,
}

impl AtomicPointer {
    pub(super) fn store(&self, x: f64, y: f64) {
        let prev = self.seq.load(Ordering::Relaxed);
        let writing = prev | 1;
        self.seq.store(writing, Ordering::Release);
        std::sync::atomic::fence(Ordering::Release);
        self.x_bits.store(x.to_bits(), Ordering::Relaxed);
        self.y_bits.store(y.to_bits(), Ordering::Relaxed);
        let next = writing.wrapping_add(1).max(2);
        self.seq.store(next, Ordering::Release);
    }

    pub(super) fn load(&self) -> Option<(f64, f64)> {
        for _ in 0..8 {
            let before = self.seq.load(Ordering::Acquire);
            if before == 0 {
                return None;
            }
            if (before & 1) != 0 {
                std::hint::spin_loop();
                continue;
            }
            let x = f64::from_bits(self.x_bits.load(Ordering::Relaxed));
            let y = f64::from_bits(self.y_bits.load(Ordering::Relaxed));
            std::sync::atomic::fence(Ordering::Acquire);
            if self.seq.load(Ordering::Relaxed) == before {
                return Some((x, y));
            }
        }
        None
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
    last_pointer: Arc<AtomicPointer>,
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
        last_pointer: Arc<AtomicPointer>,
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

    /// Registers a UI-thread callback invoked for every `BusMessage::Action` delivered by `garyd`
    /// or emitted by a built-in plugin via `Effect::EmitAction`.
    pub fn on_action(&self, cb: impl Fn(&str) + 'static) {
        self.callbacks.actions.borrow_mut().push(Rc::new(cb));
    }

    /// Registers a UI-thread callback invoked after the live shell applies a theme change.
    pub fn on_theme(&self, cb: impl Fn(&Theme) + 'static) {
        self.callbacks.themes.borrow_mut().push(Rc::new(cb));
    }

    /// Registers a UI-thread callback invoked for desktop pointer-down events while
    /// [`Self::set_desktop_click_active`] or any shell surface is active.
    pub fn on_desktop_click(&self, cb: impl Fn(f64, f64) + 'static) {
        self.callbacks.desktop_clicks.borrow_mut().push(Rc::new(cb));
    }

    /// Registers a UI-thread callback invoked when the active audio output device changes.
    pub fn on_audio_output(&self, cb: impl Fn(Option<AudioDeviceState>) + 'static) {
        self.callbacks.audio_outputs.borrow_mut().push(Rc::new(cb));
    }

    /// Publishes the latest equalizer summary onto `AudioSnapshot.eq_summary` for Menu Bar Panels.
    pub fn set_equalizer_summary(&self, summary: EqualizerSummary) {
        drop(self.bg_tx.send(BackgroundSignal::EqSummaryChanged(summary)));
        self.wake();
    }

    /// Broadcasts an internal shell action (such as `"gary-theme:toggle"`) to attached overlays.
    pub fn emit_action(&self, action: &str) {
        drop(
            self.bg_tx
                .send(BackgroundSignal::DaemonAction(action.to_owned())),
        );
        self.wake();
    }

    /// Applies a theme update on the live shell (with `preview == true` for transient previews).
    pub fn apply_theme(&self, theme: Theme, preview: bool) {
        drop(
            self.bg_tx
                .send(BackgroundSignal::DaemonTheme { theme, preview }),
        );
        self.wake();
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
        let ptr = self.last_pointer.load();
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
