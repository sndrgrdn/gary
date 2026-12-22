//! Floating Rune overlay host for the Camera Gary App with immediate capture teardown on hide.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use gary_shell::live::{LiveAppState, LiveShellBridge};
use gary_shell::now_wall;
use gary_types::{CameraFrame, InvariantViolation, Permission, Platform, Rect, SurfaceLayer};
use gary_ui::ThemeTokens;
use rune::{
    Align, App, DisplayTarget, El, Key, KeyEvent, KeyPolicy, OverlayHandle, OverlayInput,
    OverlayLevel, OverlayOptions, OverlaySpec, Pixels, ScreenEdge, Tx, WindowBackdrop,
};

use crate::image_ops::process_frame;
use crate::prefs::CameraPrefs;
use crate::state::{CameraEffect, CameraEvent, CameraFeedback, CameraMachine, CameraPhase};
use crate::view::{
    CAMERA_SHADOW_PAD, CAMERA_WIDTH, CameraActionFn, CameraUiAction, render_camera_padded,
};

const CAMERA_TOP_MARGIN: f32 = 88.0;
const OVERLAY_WIDTH: f32 = CAMERA_WIDTH + CAMERA_SHADOW_PAD * 2.0;

/// Overlay state owning the camera machine, latest RGBA frame, prefs path, and live capture guard.
pub struct CameraOverlayState {
    machine: CameraMachine,
    latest_raw: Option<CameraFrame>,
    display_pixels: Option<Pixels>,
    capture_guard: Option<Box<dyn Send>>,
    shown_origin: Option<(f64, f64)>,
    rendered_height: Cell<f32>,
    prefs_path: PathBuf,
    tokens: ThemeTokens,
    bridge: LiveShellBridge,
    platform: Arc<dyn Platform>,
    handle: Arc<OnceLock<OverlayHandle<Self>>>,
    on_action: CameraActionFn,
}

impl CameraOverlayState {
    /// Checks state machine invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.machine.check_invariants()
    }

    fn toggle(&mut self, tx: &mut Tx) {
        let fx = self.machine.step(CameraEvent::Toggle);
        self.apply_effects(fx);
        if self.machine.is_open() {
            self.refresh_context();
        }
        tx.instant();
    }

    fn open(&mut self, tx: &mut Tx) {
        let was_open = self.machine.is_open();
        let fx = self.machine.step(CameraEvent::Open);
        self.apply_effects(fx);
        if !was_open && self.machine.is_open() {
            self.refresh_context();
        }
        tx.instant();
    }

    fn refresh_context(&mut self) {
        let perm = self.platform.permissions().check(Permission::Camera);
        let devices = self.platform.camera_devices();
        let fx = self.machine.step(CameraEvent::SetContext {
            permission: perm,
            devices,
        });
        self.apply_effects(fx);
        self.refresh_system_effects();
    }

    fn refresh_system_effects(&mut self) {
        let dev_id = match self.machine.phase() {
            CameraPhase::Open {
                selected_device_id, ..
            } => selected_device_id.as_deref(),
            CameraPhase::Hidden => None,
        };
        let eff = self.platform.camera_system_effects(dev_id);
        drop(self.machine.step(CameraEvent::SetSystemEffects(eff)));
    }

    fn dispatch(&mut self, event: CameraEvent, tx: &mut Tx) {
        let rebuild = matches!(
            event,
            CameraEvent::ToggleMirror
                | CameraEvent::ToggleFlipVertical
                | CameraEvent::RotateClockwise
                | CameraEvent::SetRotation(_)
                | CameraEvent::StepZoom(_)
                | CameraEvent::ResetAdjustments
        );
        let refresh_fx = matches!(
            event,
            CameraEvent::NextCamera | CameraEvent::SelectCamera(_)
        );
        let fx = self.machine.step(event);
        if rebuild {
            self.rebuild_display_pixels();
        }
        self.apply_effects(fx);
        if refresh_fx {
            self.refresh_system_effects();
        }
        tx.instant();
    }

    fn on_frame(&mut self, frame: CameraFrame) {
        if !self.machine.is_open() {
            return;
        }
        self.latest_raw = Some(frame);
        self.rebuild_display_pixels();
        let fx = self.machine.step(CameraEvent::FrameReceived);
        self.apply_effects(fx);
    }

    fn oriented_rgba(&self) -> Option<(Vec<u8>, u32, u32)> {
        let raw = self.latest_raw.as_ref()?;
        Some(process_frame(
            &raw.rgba,
            raw.width,
            raw.height,
            self.machine.adjustments(),
        ))
    }

    fn rebuild_display_pixels(&mut self) {
        self.display_pixels = self
            .oriented_rgba()
            .map(|(buf, w, h)| Pixels::from_rgba(w, h, buf));
    }

    fn apply_effects(&mut self, effects: Vec<CameraEffect>) {
        for effect in effects {
            match effect {
                CameraEffect::Show => {
                    let display = self.bridge.display_frame_for_pointer();
                    self.shown_origin = origin_for_display(display, CAMERA_TOP_MARGIN);
                    self.bridge.set_desktop_click_active(true);
                    if let Some(handle) = self.handle.get() {
                        handle.set_display(DisplayTarget::UnderPointer);
                        handle.place(
                            ScreenEdge::Top,
                            (CAMERA_TOP_MARGIN - CAMERA_SHADOW_PAD).max(0.0),
                        );
                        handle.show();
                        handle.request_keys();
                    }
                }
                CameraEffect::Hide => {
                    self.shown_origin = None;
                    self.latest_raw = None;
                    self.display_pixels = None;
                    self.bridge.set_desktop_click_active(false);
                    if let Some(handle) = self.handle.get() {
                        handle.release_keys();
                        handle.hide();
                    }
                }
                CameraEffect::StopCapture => {
                    drop(self.capture_guard.take());
                }
                CameraEffect::StartCapture(device_id, resolution) => {
                    drop(self.capture_guard.take());
                    let Some(frame_handle) = self.handle.get().cloned() else {
                        continue;
                    };
                    let err_handle = frame_handle.clone();
                    let res = self.platform.start_camera_capture(
                        device_id.as_deref(),
                        resolution,
                        Arc::new(move |frame| {
                            frame_handle.update(move |state, tx| {
                                state.on_frame(frame);
                                tx.instant();
                            });
                        }),
                        Arc::new(move |err| {
                            err_handle.update(move |state, tx| {
                                state.dispatch(CameraEvent::CaptureFailed(err), tx);
                            });
                        }),
                    );
                    match res {
                        Ok(guard) => self.capture_guard = Some(guard),
                        Err(err) => {
                            let fx = self.machine.step(CameraEvent::CaptureFailed(err));
                            drop(fx);
                        }
                    }
                }
                CameraEffect::SetCenterStage(enabled) => {
                    let _ = self.platform.set_camera_center_stage(enabled);
                    self.refresh_system_effects();
                }
                CameraEffect::ShowVideoEffects => {
                    let _ = self.platform.show_camera_video_effects();
                    self.refresh_system_effects();
                }
                CameraEffect::SavePrefs => {
                    let prefs = CameraPrefs {
                        preferred_device_id: self
                            .machine
                            .preferred_device_id()
                            .map(ToOwned::to_owned),
                        adjustments: *self.machine.adjustments(),
                    };
                    let path = self.prefs_path.clone();
                    spawn_bg("gary-camera-save-prefs", move || {
                        if let Err(err) = prefs.save(&path) {
                            eprintln!("gary-camera: save prefs: {err}");
                        }
                    });
                }
                CameraEffect::CopyPhoto => {
                    if let Some((buf, w, h)) = self.oriented_rgba() {
                        let platform = Arc::clone(&self.platform);
                        let handle = self.handle.get().cloned();
                        spawn_bg("gary-camera-copy", move || {
                            let ok = platform.write_clipboard_image_png(&buf, w, h);
                            if let Some(handle) = handle {
                                handle.update(move |s, tx| {
                                    let fb = if ok {
                                        CameraFeedback::CopiedPhoto
                                    } else {
                                        CameraFeedback::Error("Failed to copy photo".to_owned())
                                    };
                                    s.dispatch(CameraEvent::SetFeedback(Some(fb)), tx);
                                });
                            }
                        });
                    }
                }
                CameraEffect::SavePhoto => {
                    if let Some((buf, w, h)) = self.oriented_rgba() {
                        let platform = Arc::clone(&self.platform);
                        let handle = self.handle.get().cloned();
                        let unix = (now_wall().as_micros() / 1_000_000).max(0);
                        let filename = format!("Gary Camera {unix}.png");
                        let dest = desktop_path().join(&filename);
                        spawn_bg("gary-camera-save", move || {
                            let res = platform.save_image_png(&dest, &buf, w, h);
                            if let Some(handle) = handle {
                                handle.update(move |s, tx| {
                                    let fb = match res {
                                        Ok(()) => CameraFeedback::SavedPhoto(filename),
                                        Err(err) => CameraFeedback::Error(err),
                                    };
                                    s.dispatch(CameraEvent::SetFeedback(Some(fb)), tx);
                                });
                            }
                        });
                    }
                }
                CameraEffect::RequestPermission => {
                    let platform = Arc::clone(&self.platform);
                    let handle = self.handle.get().cloned();
                    spawn_bg("gary-camera-auth", move || {
                        let perm = platform.permissions().request(Permission::Camera);
                        let devices = platform.camera_devices();
                        if let Some(handle) = handle {
                            handle.update(move |s, tx| {
                                s.dispatch(
                                    CameraEvent::SetContext {
                                        permission: perm,
                                        devices,
                                    },
                                    tx,
                                );
                            });
                        }
                    });
                }
            }
        }
    }
}

/// Attaches the floating Camera Gary App overlay to the live shell's [`App`].
#[must_use]
pub fn attach_camera_overlay(
    app: &mut App<LiveAppState>,
    bridge: LiveShellBridge,
) -> OverlayHandle<CameraOverlayState> {
    let platform = bridge.platform();
    let prefs_path = bridge.paths().config_dir.join("camera.json");
    let loaded = CameraPrefs::load(&prefs_path);
    let mut machine = CameraMachine::new();
    drop(machine.step(CameraEvent::LoadPrefs {
        preferred_device_id: loaded.preferred_device_id,
        adjustments: loaded.adjustments,
    }));

    let tokens = ThemeTokens::from_theme(&bridge.theme());
    let level = platform.window_level(SurfaceLayer::Overlay);
    let handle_slot: Arc<OnceLock<OverlayHandle<CameraOverlayState>>> = Arc::new(OnceLock::new());
    let cb_slot = Arc::clone(&handle_slot);
    let on_action: CameraActionFn = Arc::new(move |act| {
        if let Some(handle) = cb_slot.get() {
            let ev = match act {
                CameraUiAction::ToggleSettings => CameraEvent::ToggleSettings,
                CameraUiAction::ToggleDropdown(dd) => CameraEvent::ToggleDropdown(dd),
                CameraUiAction::CloseDropdown => CameraEvent::CloseDropdown,
                CameraUiAction::SelectCamera(id) => CameraEvent::SelectCamera(id),
                CameraUiAction::ToggleMirror => CameraEvent::ToggleMirror,
                CameraUiAction::ToggleFlipVertical => CameraEvent::ToggleFlipVertical,
                CameraUiAction::SetRotation(r) => CameraEvent::SetRotation(r),
                CameraUiAction::SetGuide(g) => CameraEvent::SetGuide(g),
                CameraUiAction::StepZoom(d) => CameraEvent::StepZoom(d),
                CameraUiAction::ResetAdjustments => CameraEvent::ResetAdjustments,
                CameraUiAction::SetResolution(res) => CameraEvent::SetResolution(res),
                CameraUiAction::ToggleCenterStage => CameraEvent::ToggleCenterStage,
                CameraUiAction::OpenVideoEffects => CameraEvent::OpenVideoEffects,
                CameraUiAction::CopyPhoto => CameraEvent::CopyPhoto,
                CameraUiAction::SavePhoto => CameraEvent::SavePhoto,
                CameraUiAction::RequestPermission => CameraEvent::RequestPermission,
                CameraUiAction::Retry => CameraEvent::Retry,
            };
            handle.update(move |state, tx| {
                state.dispatch(ev, tx);
            });
        }
    });

    let mut spec = OverlaySpec::new("gary-camera", (OVERLAY_WIDTH, 470.0), camera_view)
        .edge(ScreenEdge::Top)
        .align(Align::Center)
        .margin((CAMERA_TOP_MARGIN - CAMERA_SHADOW_PAD).max(0.0))
        .interactive(true)
        .macos_level(level)
        .window_backdrop(WindowBackdrop::None)
        .release_gpu_when_hidden()
        .fit_content_height()
        .min_size((OVERLAY_WIDTH, 1.0))
        .max_size((OVERLAY_WIDTH, 760.0))
        .options(OverlayOptions {
            display: DisplayTarget::UnderPointer,
            level: OverlayLevel::AboveOverlays,
            keys: KeyPolicy::OnDemand,
            input: OverlayInput::All,
            prewarm: false,
            ..OverlayOptions::default()
        });
    spec.on_key = Some(on_camera_key);
    spec.on_outside_press = Some(|state: &mut CameraOverlayState, _btn, tx| {
        state.dispatch(CameraEvent::Dismiss, tx);
    });

    let state = CameraOverlayState {
        machine,
        latest_raw: None,
        display_pixels: None,
        capture_guard: None,
        shown_origin: None,
        rendered_height: Cell::new(470.0 - CAMERA_SHADOW_PAD * 2.0),
        prefs_path,
        tokens,
        bridge: bridge.clone(),
        platform,
        handle: Arc::clone(&handle_slot),
        on_action,
    };
    let handle = app.overlay(spec, state);
    drop(handle_slot.set(handle.clone()));

    let action_handle = handle.clone();
    bridge.on_action(move |action| match action {
        "gary-camera:toggle" => {
            action_handle.update(|state, tx| {
                state.toggle(tx);
            });
        }
        "gary-camera:open" => {
            action_handle.update(|state, tx| {
                state.open(tx);
            });
        }
        _ => {}
    });

    let theme_handle = handle.clone();
    bridge.on_theme(move |theme| {
        let next = ThemeTokens::from_theme(theme);
        theme_handle.update(move |state, tx| {
            state.tokens = next;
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
                && !point_in_camera_rect(origin, CAMERA_WIDTH, state.rendered_height.get(), x, y)
            {
                state.dispatch(CameraEvent::Dismiss, tx);
            }
        });
    });

    handle
}

fn camera_view(state: &CameraOverlayState, cx: &mut rune::Cx<CameraOverlayState>) -> El {
    state
        .rendered_height
        .set((cx.window_size().1 - CAMERA_SHADOW_PAD * 2.0).max(1.0));
    render_camera_padded(
        state.machine.phase(),
        state.display_pixels.as_ref(),
        &state.tokens,
        Some(&state.on_action),
    )
}

fn origin_for_display(display: Option<Rect>, margin: f32) -> Option<(f64, f64)> {
    let display = display?;
    let x = display.origin.x + ((display.size.width - f64::from(CAMERA_WIDTH)) * 0.5).max(0.0);
    let y = display.origin.y + f64::from(margin);
    Some((x, y))
}

fn point_in_camera_rect(origin: (f64, f64), width: f32, height: f32, x: f64, y: f64) -> bool {
    let (ox, oy) = origin;
    x >= ox && x <= ox + f64::from(width) && y >= oy && y <= oy + f64::from(height)
}

fn on_camera_key(state: &mut CameraOverlayState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !state.machine.is_open() {
        return false;
    }
    let event = match &ev.key {
        Key::Escape => CameraEvent::Dismiss,
        Key::Enter => match state.machine.phase() {
            CameraPhase::Open {
                status: crate::state::CameraStatus::NeedsPermission,
                ..
            } => CameraEvent::RequestPermission,
            _ => CameraEvent::CopyPhoto,
        },
        Key::Command('s') | Key::Command('S') => CameraEvent::SavePhoto,
        Key::Text(s) if ev.mods.cmd && s.eq_ignore_ascii_case("s") => CameraEvent::SavePhoto,
        Key::Text(s) if !ev.mods.cmd && !ev.mods.ctrl && s.eq_ignore_ascii_case("s") => {
            CameraEvent::ToggleSettings
        }
        Key::Text(s) if !ev.mods.cmd && !ev.mods.ctrl && s.eq_ignore_ascii_case("m") => {
            CameraEvent::ToggleMirror
        }
        Key::Text(s) if !ev.mods.cmd && !ev.mods.ctrl && s.eq_ignore_ascii_case("g") => {
            CameraEvent::CycleGuide
        }
        Key::Text(s) if !ev.mods.cmd && !ev.mods.ctrl && s.eq_ignore_ascii_case("v") => {
            CameraEvent::ToggleFlipVertical
        }
        Key::Text(s) if !ev.mods.cmd && !ev.mods.ctrl && s.eq_ignore_ascii_case("e") => {
            CameraEvent::OpenVideoEffects
        }
        Key::Text(s) if !ev.mods.cmd && !ev.mods.ctrl && s.eq_ignore_ascii_case("c") => {
            CameraEvent::NextCamera
        }
        Key::Text(s) if !ev.mods.cmd && !ev.mods.ctrl && s.eq_ignore_ascii_case("r") => {
            match state.machine.phase() {
                CameraPhase::Open {
                    status:
                        crate::state::CameraStatus::Error(_) | crate::state::CameraStatus::NoDevices,
                    ..
                } => CameraEvent::Retry,
                _ => CameraEvent::RotateClockwise,
            }
        }
        Key::Text(s) if !ev.mods.cmd && !ev.mods.ctrl && (s == "+" || s == "=") => {
            CameraEvent::StepZoom(25)
        }
        Key::Text(s) if !ev.mods.cmd && !ev.mods.ctrl && s == "-" => CameraEvent::StepZoom(-25),
        Key::Text(s) if !ev.mods.cmd && !ev.mods.ctrl && s == "0" => CameraEvent::ResetAdjustments,
        _ => return false,
    };
    state.dispatch(event, tx);
    true
}

fn desktop_path() -> PathBuf {
    #[expect(
        clippy::disallowed_methods,
        reason = "Camera Save Photo resolves user Desktop directory once at save time"
    )]
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    home.join("Desktop")
}

fn spawn_bg(name: &str, job: impl FnOnce() + Send + 'static) {
    if let Err(err) = std::thread::Builder::new().name(name.to_owned()).spawn(job) {
        eprintln!("gary-camera: spawn {name}: {err}");
    }
}
