//! Floating Rune overlay host for the Equalizer Gary App with serialized background audio worker.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use gary_shell::live::{LiveAppState, LiveShellBridge};
use gary_types::{
    AudioDeviceState, Equalizer, InvariantViolation, Permission, Platform, Rect, SurfaceLayer,
};
use gary_ui::ThemeTokens;
use rune::{
    Align, App, DisplayTarget, El, Key, KeyEvent, KeyPolicy, OverlayHandle, OverlayInput,
    OverlayLevel, OverlayOptions, OverlaySpec, ScreenEdge, Tx, WindowBackdrop,
};

use crate::presets::format_apo_text;
use crate::state::{EqualizerEffect, EqualizerEvent, EqualizerMachine, OutputState};
use crate::storage::EqualizerStore;
use crate::view::{
    EQ_OVERLAY_WIDTH, EQ_SHADOW_PAD, EQ_WINDOW_WIDTH, EqDispatchFn, EqHostAction, EqHostFn,
    render_equalizer_padded,
};

const EQ_TOP_MARGIN: f32 = 72.0;
const EQ_MAX_HEIGHT: f32 = 790.0;
const EQ_OVERLAY_MAX_HEIGHT: f32 = EQ_MAX_HEIGHT + EQ_SHADOW_PAD * 2.0;

/// Coalescing single-worker queue applying EQ changes off Rune's AppKit main thread.
struct AudioWorker {
    queue: Arc<(Mutex<Option<Option<Equalizer>>>, Condvar)>,
}

impl AudioWorker {
    fn spawn(
        platform: Arc<dyn Platform>,
        handle_slot: Arc<OnceLock<OverlayHandle<EqOverlayState>>>,
    ) -> Self {
        let queue = Arc::new((Mutex::new(None), Condvar::new()));
        let worker_queue = Arc::clone(&queue);
        if let Err(err) = std::thread::Builder::new()
            .name("gary-eq-dsp".to_owned())
            .spawn(move || {
                loop {
                    let next = {
                        let Ok(mut g) = worker_queue.0.lock() else {
                            return;
                        };
                        loop {
                            if let Some(pending) = g.take() {
                                break pending;
                            }
                            let Ok(waited) = worker_queue.1.wait(g) else {
                                return;
                            };
                            g = waited;
                        }
                    };
                    let result = platform.set_equalizer(next);
                    if let Some(handle) = handle_slot.get() {
                        let prob = result.err();
                        handle.update(move |state, tx| {
                            state.dispatch(EqualizerEvent::SetProblem(prob), tx);
                            if state.machine.is_open() {
                                tx.instant();
                            }
                        });
                    }
                }
            })
        {
            eprintln!("gary-equalizer: failed to spawn audio worker: {err}");
        }
        Self { queue }
    }

    fn submit(&self, eq: Option<Equalizer>) {
        let guard = self.queue.0.lock();
        if let Ok(mut g) = guard {
            *g = Some(eq);
            self.queue.1.notify_one();
        }
    }
}

/// Coalescing background writer persisting `equalizer.json` off AppKit's main thread.
struct StoreWriter {
    queue: Arc<(Mutex<Option<EqualizerStore>>, Condvar)>,
}

impl StoreWriter {
    fn spawn(store_path: PathBuf) -> Self {
        let queue = Arc::new((Mutex::new(None), Condvar::new()));
        let worker_queue = Arc::clone(&queue);
        if let Err(err) = std::thread::Builder::new()
            .name("gary-eq-save".to_owned())
            .spawn(move || {
                loop {
                    let next: EqualizerStore = {
                        let Ok(mut g) = worker_queue.0.lock() else {
                            return;
                        };
                        loop {
                            if let Some(pending) = g.take() {
                                break pending;
                            }
                            let Ok(waited) = worker_queue.1.wait(g) else {
                                return;
                            };
                            g = waited;
                        }
                    };
                    if let Err(err) = next.save(&store_path) {
                        eprintln!("gary-equalizer: {err}");
                    }
                }
            })
        {
            eprintln!("gary-equalizer: failed to spawn store writer: {err}");
        }
        Self { queue }
    }

    fn submit(&self, store: EqualizerStore) {
        let guard = self.queue.0.lock();
        if let Ok(mut g) = guard {
            *g = Some(store);
            self.queue.1.notify_one();
        }
    }
}

/// Overlay state wrapping [`EqualizerMachine`], platform handles, and coalesced audio worker.
pub struct EqOverlayState {
    machine: EqualizerMachine,
    tokens: ThemeTokens,
    bridge: LiveShellBridge,
    platform: Arc<dyn Platform>,
    worker: AudioWorker,
    saver: StoreWriter,
    dispatch: EqDispatchFn,
    host: EqHostFn,
    handle: Arc<OnceLock<OverlayHandle<Self>>>,
    shown_origin: Option<(f64, f64)>,
    rendered_height: Cell<f32>,
}

impl EqOverlayState {
    /// Checks underlying state-machine invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.machine.check_invariants()
    }

    fn dispatch(&mut self, event: EqualizerEvent, tx: &mut Tx) {
        let effects = self.machine.step(event);
        for effect in effects {
            match effect {
                EqualizerEffect::Show => {
                    self.bridge.set_desktop_click_active(true);
                    let display = self.bridge.display_frame_for_pointer();
                    self.shown_origin = origin_for_display(display);
                    if let Some(handle) = self.handle.get() {
                        handle.set_display(DisplayTarget::UnderPointer);
                        handle.show();
                        handle.request_keys();
                    }
                    tx.instant();
                }
                EqualizerEffect::Hide => {
                    self.bridge.set_desktop_click_active(false);
                    self.shown_origin = None;
                    if let Some(handle) = self.handle.get() {
                        handle.release_keys();
                        handle.hide();
                    }
                }
                EqualizerEffect::ApplyAudio(eq) => {
                    self.worker.submit(eq);
                }
                EqualizerEffect::PersistStore => {
                    self.saver.submit(self.machine.store().clone());
                }
                EqualizerEffect::PublishSummary(summary) => {
                    self.bridge.set_equalizer_summary(summary);
                }
            }
        }
    }

    fn handle_host_action(&mut self, action: EqHostAction, tx: &mut Tx) {
        match action {
            EqHostAction::PasteAutoEq => match self.platform.read_clipboard_text() {
                Some(raw) => self.dispatch(EqualizerEvent::ImportApoText(raw), tx),
                None => self.dispatch(EqualizerEvent::ImportApoText(String::new()), tx),
            },
            EqHostAction::CopyAutoEq => {
                if let Some(eq) = self.machine.preview_equalizer() {
                    let formatted = format_apo_text(eq.preamp, &eq.bands);
                    let _ = self.platform.write_clipboard_text(&formatted);
                }
            }
            EqHostAction::OpenAudioCaptureSettings => {
                let _ = self
                    .platform
                    .permissions()
                    .open_settings(Some(Permission::AudioCapture));
            }
        }
    }
}

fn device_to_output(device: Option<AudioDeviceState>) -> OutputState {
    match device {
        Some(dev) => OutputState::Connected {
            id: dev.id,
            name: dev.name,
            transport: dev.transport,
        },
        None => OutputState::Disconnected,
    }
}

fn origin_for_display(display: Option<Rect>) -> Option<(f64, f64)> {
    let rect = display?;
    let x = rect.origin.x + ((rect.size.width - f64::from(EQ_WINDOW_WIDTH)) * 0.5).max(0.0);
    let y = rect.origin.y + f64::from(EQ_TOP_MARGIN) + f64::from(EQ_SHADOW_PAD);
    Some((x, y))
}

fn on_eq_key(state: &mut EqOverlayState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !state.machine.is_open() {
        return false;
    }
    if ev.key == Key::Escape {
        state.dispatch(EqualizerEvent::Close, tx);
        return true;
    }
    false
}

fn on_eq_outside_press(state: &mut EqOverlayState, _button: rune::PointerButton, tx: &mut Tx) {
    state.dispatch(EqualizerEvent::Close, tx);
}

fn point_in_eq_rect(origin: (f64, f64), width: f32, height: f32, x: f64, y: f64) -> bool {
    let (ox, oy) = origin;
    x >= ox && x <= ox + f64::from(width) && y >= oy && y <= oy + f64::from(height)
}

fn eq_view(state: &EqOverlayState, cx: &mut rune::Cx<EqOverlayState>) -> El {
    state
        .rendered_height
        .set((cx.window_size().1 - EQ_SHADOW_PAD * 2.0).max(1.0));
    render_equalizer_padded(
        &state.machine,
        &state.tokens,
        Some(&state.dispatch),
        Some(&state.host),
    )
}

/// Attaches the Equalizer Gary App overlay to the live Rune shell.
pub fn attach_equalizer_overlay(
    app: &mut App<LiveAppState>,
    bridge: LiveShellBridge,
) -> OverlayHandle<EqOverlayState> {
    let platform = bridge.platform();
    let store_path = bridge.paths().config_dir.join("equalizer.json");
    let store = EqualizerStore::load(&store_path);
    let mut machine = EqualizerMachine::new(store);
    let initial_output = device_to_output(platform.audio_snapshot().output);
    let startup_effects = machine.step(EqualizerEvent::SetOutput(initial_output));
    let tokens = ThemeTokens::from_theme(&bridge.theme());
    let level = platform.window_level(SurfaceLayer::Overlay);

    let handle_slot: Arc<OnceLock<OverlayHandle<EqOverlayState>>> = Arc::new(OnceLock::new());
    let worker = AudioWorker::spawn(Arc::clone(&platform), Arc::clone(&handle_slot));
    let saver = StoreWriter::spawn(store_path);
    for effect in startup_effects {
        match effect {
            EqualizerEffect::ApplyAudio(eq) => worker.submit(eq),
            EqualizerEffect::PublishSummary(summary) => bridge.set_equalizer_summary(summary),
            EqualizerEffect::Show | EqualizerEffect::Hide | EqualizerEffect::PersistStore => {}
        }
    }

    let dispatch_slot = Arc::clone(&handle_slot);
    let dispatch: EqDispatchFn = Arc::new(move |ev| {
        if let Some(handle) = dispatch_slot.get() {
            handle.update_urgent(move |state, tx| {
                state.dispatch(ev, tx);
                if state.machine.is_open() {
                    tx.instant();
                }
            });
        }
    });

    let host_slot = Arc::clone(&handle_slot);
    let host: EqHostFn = Arc::new(move |act| {
        if let Some(handle) = host_slot.get() {
            handle.update_urgent(move |state, tx| {
                state.handle_host_action(act, tx);
                if state.machine.is_open() {
                    tx.instant();
                }
            });
        }
    });

    let mut spec = OverlaySpec::new("gary-equalizer", (EQ_OVERLAY_WIDTH, 500.0), eq_view)
        .edge(ScreenEdge::Top)
        .align(Align::Center)
        .margin(EQ_TOP_MARGIN)
        .interactive(true)
        .macos_level(level)
        .window_backdrop(WindowBackdrop::None)
        .release_gpu_when_hidden()
        .fit_content_height()
        .min_size((EQ_OVERLAY_WIDTH, 1.0))
        .max_size((EQ_OVERLAY_WIDTH, EQ_OVERLAY_MAX_HEIGHT))
        .options(OverlayOptions {
            display: DisplayTarget::UnderPointer,
            level: OverlayLevel::AboveOverlays,
            keys: KeyPolicy::OnDemand,
            input: OverlayInput::All,
            prewarm: false,
            ..OverlayOptions::default()
        });
    spec.on_key = Some(on_eq_key);
    spec.on_outside_press = Some(on_eq_outside_press);

    let state = EqOverlayState {
        machine,
        tokens,
        bridge: bridge.clone(),
        platform,
        worker,
        saver,
        dispatch,
        host,
        handle: Arc::clone(&handle_slot),
        shown_origin: None,
        rendered_height: Cell::new(500.0),
    };
    let handle = app.overlay(spec, state);
    drop(handle_slot.set(handle.clone()));

    let action_handle = handle.clone();
    bridge.on_action(move |action| {
        let ev = if action == "gary-equalizer:toggle" {
            Some(EqualizerEvent::ToggleOpen)
        } else if action == "gary-equalizer:open" {
            Some(EqualizerEvent::Open)
        } else if action == "gary-equalizer:bypass" {
            Some(EqualizerEvent::ToggleBypass)
        } else if let Some(preset_id) = action.strip_prefix("gary-equalizer:preset:") {
            Some(EqualizerEvent::SelectPreset(preset_id.to_owned()))
        } else if let Some(raw_db) = action.strip_prefix("gary-equalizer:bass:") {
            raw_db.parse::<f64>().ok().map(EqualizerEvent::SetExtraBass)
        } else {
            None
        };
        if let Some(event) = ev {
            action_handle.update_urgent(move |state, tx| {
                state.dispatch(event, tx);
                if state.machine.is_open() {
                    tx.instant();
                }
            });
        }
    });

    let audio_handle = handle.clone();
    bridge.on_audio_output(move |output| {
        let next = device_to_output(output);
        audio_handle.update(move |state, tx| {
            state.dispatch(EqualizerEvent::SetOutput(next), tx);
            if state.machine.is_open() {
                tx.instant();
            }
        });
    });

    let theme_handle = handle.clone();
    bridge.on_theme(move |theme| {
        let next_tokens = ThemeTokens::from_theme(theme);
        theme_handle.update(move |state, tx| {
            state.tokens = next_tokens;
            if state.machine.is_open() {
                tx.instant();
            }
        });
    });

    let click_handle = handle.clone();
    bridge.on_desktop_click(move |x, y| {
        click_handle.update(move |state, tx| {
            if !state.machine.is_open() {
                return;
            }
            if let Some(origin) = state.shown_origin
                && !point_in_eq_rect(origin, EQ_WINDOW_WIDTH, state.rendered_height.get(), x, y)
            {
                state.dispatch(EqualizerEvent::Close, tx);
                tx.instant();
            }
        });
    });

    handle
}
