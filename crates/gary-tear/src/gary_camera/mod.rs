//! Deep-water Tear model for the `gary-camera` Gary App.

mod render_check;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gary_camera::{
    CameraAdjustments, CameraDropdown, CameraEffect, CameraEvent, CameraMachine, CameraPhase,
    CameraStatus, process_frame,
};
use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{
    CameraDevice, CameraPosition, CameraResolution, CameraSystemEffects, Permission,
    PermissionState, Platform,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::ui_check::assert_true;

static VISUAL_CHECKED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CameraAction {
    Toggle,
    Open,
    Dismiss,
    GrantContext,
    DenyContext,
    EmptyDevicesContext,
    EnableCenterStageContext,
    FrameReceived,
    CaptureFailed,
    ToggleSettings,
    ToggleDeviceDropdown,
    ToggleGuideDropdown,
    ToggleRotationDropdown,
    CloseDropdown,
    ToggleMirror,
    ToggleFlipVertical,
    RotateClockwise,
    CycleGuide,
    ZoomIn,
    ZoomOut,
    ResetAdjustments,
    CycleResolution,
    ToggleCenterStage,
    OpenVideoEffects,
    NextCamera,
    CopyPhoto,
    SavePhoto,
    RequestPermission,
    Retry,
}

fn sample_devices() -> Vec<CameraDevice> {
    vec![
        CameraDevice {
            id: "cam-builtin".to_owned(),
            name: "FaceTime HD Camera".to_owned(),
            is_default: true,
            position: CameraPosition::Front,
            center_stage_supported: true,
        },
        CameraDevice {
            id: "cam-ext".to_owned(),
            name: "Studio Camera".to_owned(),
            is_default: false,
            position: CameraPosition::External,
            center_stage_supported: false,
        },
    ]
}

struct CameraApp {
    machine: CameraMachine,
    fake: FakePlatform,
    guard: Option<Box<dyn Send>>,
}

impl CameraApp {
    fn open() -> Result<Self, Failure> {
        if !VISUAL_CHECKED.swap(true, Ordering::Relaxed) {
            render_check::verify_camera_layouts()?;
        }
        Ok(Self {
            machine: CameraMachine::new(),
            fake: FakePlatform::new(),
            guard: None,
        })
    }

    fn apply(&mut self, action: CameraAction) -> Result<Value, Failure> {
        let ev = match action {
            CameraAction::Toggle => CameraEvent::Toggle,
            CameraAction::Open => CameraEvent::Open,
            CameraAction::Dismiss => CameraEvent::Dismiss,
            CameraAction::GrantContext => CameraEvent::SetContext {
                permission: PermissionState::Granted,
                devices: sample_devices(),
            },
            CameraAction::DenyContext => CameraEvent::SetContext {
                permission: PermissionState::Denied,
                devices: Vec::new(),
            },
            CameraAction::EmptyDevicesContext => CameraEvent::SetContext {
                permission: PermissionState::Granted,
                devices: Vec::new(),
            },
            CameraAction::EnableCenterStageContext => {
                let fx = CameraSystemEffects {
                    center_stage_supported: true,
                    center_stage_enabled: false,
                    portrait_enabled: true,
                    studio_light_enabled: false,
                };
                self.fake.set_camera_effects(fx);
                CameraEvent::SetSystemEffects(fx)
            }
            CameraAction::FrameReceived => CameraEvent::FrameReceived,
            CameraAction::CaptureFailed => CameraEvent::CaptureFailed("disconnected".to_owned()),
            CameraAction::ToggleSettings => CameraEvent::ToggleSettings,
            CameraAction::ToggleDeviceDropdown => {
                CameraEvent::ToggleDropdown(CameraDropdown::Device)
            }
            CameraAction::ToggleGuideDropdown => CameraEvent::ToggleDropdown(CameraDropdown::Guide),
            CameraAction::ToggleRotationDropdown => {
                CameraEvent::ToggleDropdown(CameraDropdown::Rotation)
            }
            CameraAction::CloseDropdown => CameraEvent::CloseDropdown,
            CameraAction::ToggleMirror => CameraEvent::ToggleMirror,
            CameraAction::ToggleFlipVertical => CameraEvent::ToggleFlipVertical,
            CameraAction::RotateClockwise => CameraEvent::RotateClockwise,
            CameraAction::CycleGuide => CameraEvent::CycleGuide,
            CameraAction::ZoomIn => CameraEvent::StepZoom(25),
            CameraAction::ZoomOut => CameraEvent::StepZoom(-25),
            CameraAction::ResetAdjustments => CameraEvent::ResetAdjustments,
            CameraAction::CycleResolution => {
                CameraEvent::SetResolution(self.machine.adjustments().resolution.next())
            }
            CameraAction::ToggleCenterStage => CameraEvent::ToggleCenterStage,
            CameraAction::OpenVideoEffects => CameraEvent::OpenVideoEffects,
            CameraAction::NextCamera => CameraEvent::NextCamera,
            CameraAction::CopyPhoto => CameraEvent::CopyPhoto,
            CameraAction::SavePhoto => CameraEvent::SavePhoto,
            CameraAction::RequestPermission => CameraEvent::RequestPermission,
            CameraAction::Retry => CameraEvent::Retry,
        };
        let had_guard = self.guard.is_some();
        let was_open = self.machine.is_open();
        let fx = self.machine.step(ev);
        apply_fx(&mut self.machine, &self.fake, &mut self.guard, &fx)?;
        self.machine
            .check_invariants()
            .map_err(|e| Failure::assert("camera-invariants", e.to_string()))?;

        if self.machine.is_open() {
            let sample = [100u8, 120, 140, 255].repeat(8 * 6);
            let adj: &CameraAdjustments = self.machine.adjustments();
            let (out, ow, oh) = process_frame(&sample, 8, 6, adj);
            assert_true(
                out.len() == (ow as usize) * (oh as usize) * 4,
                "camera-process-frame-len",
                format!("unexpected buffer len {} for {ow}x{oh}", out.len()),
            )?;
        }

        if was_open && !self.machine.is_open() {
            assert_true(
                fx.contains(&CameraEffect::StopCapture),
                "camera-stop-effect-on-hide",
                "expected StopCapture effect when hiding",
            )?;
            assert_true(
                self.guard.is_none(),
                "camera-guard-dropped-on-hide",
                "capture guard still active after hide",
            )?;
            let muts = self.fake.take_mutations();
            if had_guard {
                assert_true(
                    muts.iter()
                        .any(|m| matches!(m, FakeMutation::StopCameraCapture)),
                    "camera-stop-mutation-recorded",
                    "expected StopCameraCapture mutation when hiding",
                )?;
            }
        } else {
            drop(self.fake.take_mutations());
            if let CameraPhase::Open { status, .. } = self.machine.phase()
                && *status == CameraStatus::Streaming
            {
                assert_true(
                    self.guard.is_some(),
                    "camera-guard-streaming",
                    "streaming state invariant",
                )?;
            }
        }
        Ok(json!({ "open": self.machine.is_open() }))
    }
}

fn apply_fx(
    machine: &mut CameraMachine,
    fake: &FakePlatform,
    guard: &mut Option<Box<dyn Send>>,
    effects: &[CameraEffect],
) -> Result<(), Failure> {
    for fx in effects {
        match fx {
            CameraEffect::Show | CameraEffect::Hide | CameraEffect::SavePrefs => {}
            CameraEffect::StopCapture => {
                drop(guard.take());
            }
            CameraEffect::StartCapture(dev, res) => {
                drop(guard.take());
                let resolution: CameraResolution = *res;
                let res = fake.start_camera_capture(
                    dev.as_deref(),
                    resolution,
                    Arc::new(|_| {}),
                    Arc::new(|_| {}),
                );
                match res {
                    Ok(g) => *guard = Some(g),
                    Err(err) => {
                        drop(machine.step(CameraEvent::CaptureFailed(err)));
                    }
                }
            }
            CameraEffect::SetCenterStage(enabled) => {
                let _ = fake.set_camera_center_stage(*enabled);
            }
            CameraEffect::ShowVideoEffects => {
                let _ = fake.show_camera_video_effects();
            }
            CameraEffect::CopyPhoto => {
                let _ = fake.write_clipboard_image_png(&[0u8; 16], 2, 2);
            }
            CameraEffect::SavePhoto => {
                let p = PathBuf::from("/tmp/gary-camera-test.png");
                fake.save_image_png(&p, &[0u8; 16], 2, 2)
                    .map_err(|e| Failure::assert("save-photo", e))?;
            }
            CameraEffect::RequestPermission => {
                let _ = fake.permissions().request(Permission::Camera);
            }
        }
    }
    Ok(())
}

struct CameraHost;

impl Host for CameraHost {
    type App = CameraApp;
    type Action = CameraAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<CameraApp, Failure> {
        CameraApp::open()
    }

    fn act(
        &self,
        app: &mut CameraApp,
        action: CameraAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &CameraApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({ "open": app.machine.is_open() }))
    }
}

pub struct GaryCameraTest;

impl Test for GaryCameraTest {
    type State = ();
    type Action = CameraAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-camera".to_owned(),
            description: Some(
                "gary-camera: capture lifecycle, dropdowns, persistence, Video Effects, Center Stage, resolution presets, guides, zoom/rotate/flip, stop-on-hide, and Rune layout checks"
                    .to_owned(),
            ),
            max_steps: Some(26),
            bug: None,
            services: None,
            hosts: vec!["camera".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("camera", CameraHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<CameraAction>> {
        vec![
            Choice::exact(CameraAction::Toggle).weight(2),
            Choice::exact(CameraAction::Open),
            Choice::exact(CameraAction::Dismiss),
            Choice::exact(CameraAction::GrantContext).weight(2),
            Choice::exact(CameraAction::DenyContext),
            Choice::exact(CameraAction::EmptyDevicesContext),
            Choice::exact(CameraAction::EnableCenterStageContext),
            Choice::exact(CameraAction::FrameReceived).weight(2),
            Choice::exact(CameraAction::CaptureFailed),
            Choice::exact(CameraAction::ToggleSettings).weight(2),
            Choice::exact(CameraAction::ToggleDeviceDropdown),
            Choice::exact(CameraAction::ToggleGuideDropdown),
            Choice::exact(CameraAction::ToggleRotationDropdown),
            Choice::exact(CameraAction::CloseDropdown),
            Choice::exact(CameraAction::ToggleMirror),
            Choice::exact(CameraAction::ToggleFlipVertical),
            Choice::exact(CameraAction::RotateClockwise),
            Choice::exact(CameraAction::CycleGuide),
            Choice::exact(CameraAction::ZoomIn),
            Choice::exact(CameraAction::ZoomOut),
            Choice::exact(CameraAction::ResetAdjustments),
            Choice::exact(CameraAction::CycleResolution),
            Choice::exact(CameraAction::ToggleCenterStage),
            Choice::exact(CameraAction::OpenVideoEffects),
            Choice::exact(CameraAction::NextCamera),
            Choice::exact(CameraAction::CopyPhoto),
            Choice::exact(CameraAction::SavePhoto),
            Choice::exact(CameraAction::RequestPermission),
            Choice::exact(CameraAction::Retry),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: CameraAction) -> Result<(), Failure> {
        w.send("camera", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<CameraApp>("camera");
        app.machine
            .check_invariants()
            .map_err(|e| Failure::assert("camera-invariant", e.to_string()))
    }
}
