//! Headless Rune layout checks for `gary-camera` across dark/light themes, status modes,
//! framing guides, expanded Settings drawer, and anchored Tinted Glass dropdown menus.

use gary_camera::{
    CAMERA_SHADOW_PAD, CAMERA_WIDTH, CameraAdjustments, CameraDropdown, CameraOverlayGuide,
    CameraPhase, CameraRotation, CameraStatus, render_camera_padded,
};
use gary_types::{
    CameraDevice, CameraPosition, CameraResolution, CameraSystemEffects, PermissionState,
};
use gary_ui::ThemeTokens;
use rune::render::cpu_boot::attach_text;
use rune::{El, Env, Pixels, Runtime};
use tear_host::Failure;

use crate::ui_check::{SCALE, assert_true, dark_tokens, find_by_key, light_tokens};

const VIEW_W: f32 = CAMERA_WIDTH + CAMERA_SHADOW_PAD * 2.0;
const VIEW_H: f32 = 760.0;

struct CamRenderState {
    phase: CameraPhase,
    tokens: ThemeTokens,
    frame: Option<Pixels>,
}

fn cam_view(state: &CamRenderState, _cx: &mut rune::Cx<CamRenderState>) -> El {
    render_camera_padded(&state.phase, state.frame.as_ref(), &state.tokens, None)
}

fn sample_devices() -> Vec<CameraDevice> {
    vec![
        CameraDevice {
            id: "cam-0".to_owned(),
            name: "FaceTime HD Camera".to_owned(),
            is_default: true,
            position: CameraPosition::Front,
            center_stage_supported: true,
        },
        CameraDevice {
            id: "cam-1".to_owned(),
            name: "Studio Display Camera".to_owned(),
            is_default: false,
            position: CameraPosition::External,
            center_stage_supported: false,
        },
    ]
}

struct LayoutCase {
    name: &'static str,
    phase: CameraPhase,
    frame: Option<Pixels>,
    expect_settings: bool,
    expect_guide: bool,
    expect_menu: bool,
}

#[expect(
    clippy::too_many_arguments,
    reason = "test fixture builder mirrors CameraPhase::Open fields directly"
)]
fn open_phase(
    devices: Vec<CameraDevice>,
    selected_device_id: Option<&str>,
    adjustments: CameraAdjustments,
    settings_open: bool,
    open_dropdown: Option<CameraDropdown>,
    system_effects: CameraSystemEffects,
    status: CameraStatus,
    frame_seq: u64,
    permission: PermissionState,
) -> CameraPhase {
    CameraPhase::Open {
        permission,
        devices,
        selected_device_id: selected_device_id.map(ToOwned::to_owned),
        adjustments,
        settings_open,
        open_dropdown,
        system_effects,
        status,
        feedback: None,
        frame_seq,
    }
}

pub(super) fn verify_camera_layouts() -> Result<(), Failure> {
    let sample_rgba = [90u8, 120, 180, 255].repeat(64 * 36);
    let sample_px = Pixels::from_rgba(64, 36, sample_rgba);
    let default_adj = CameraAdjustments::default();
    let tuned_adj = CameraAdjustments {
        mirrored: true,
        flip_vertical: true,
        rotation: CameraRotation::Deg90,
        zoom_pct: 175,
        guide: CameraOverlayGuide::Thirds,
        resolution: CameraResolution::Uhd4k,
    };
    let center_adj = CameraAdjustments {
        guide: CameraOverlayGuide::Center,
        ..CameraAdjustments::default()
    };
    let fx_with_cs = CameraSystemEffects {
        center_stage_supported: true,
        center_stage_enabled: true,
        portrait_enabled: true,
        studio_light_enabled: false,
    };
    let fx_no_cs = CameraSystemEffects::default();

    let cases: Vec<LayoutCase> = vec![
        LayoutCase {
            name: "needs-permission",
            phase: open_phase(
                Vec::new(),
                None,
                default_adj,
                false,
                None,
                fx_no_cs,
                CameraStatus::NeedsPermission,
                0,
                PermissionState::NotDetermined,
            ),
            frame: None,
            expect_settings: false,
            expect_guide: false,
            expect_menu: false,
        },
        LayoutCase {
            name: "no-devices",
            phase: open_phase(
                Vec::new(),
                None,
                default_adj,
                false,
                None,
                fx_no_cs,
                CameraStatus::NoDevices,
                0,
                PermissionState::Granted,
            ),
            frame: None,
            expect_settings: false,
            expect_guide: false,
            expect_menu: false,
        },
        LayoutCase {
            name: "starting",
            phase: open_phase(
                sample_devices(),
                Some("cam-0"),
                default_adj,
                false,
                None,
                fx_no_cs,
                CameraStatus::Starting,
                0,
                PermissionState::Granted,
            ),
            frame: None,
            expect_settings: false,
            expect_guide: false,
            expect_menu: false,
        },
        LayoutCase {
            name: "streaming-thirds",
            phase: open_phase(
                sample_devices(),
                Some("cam-0"),
                tuned_adj,
                false,
                None,
                fx_with_cs,
                CameraStatus::Streaming,
                3,
                PermissionState::Granted,
            ),
            frame: Some(sample_px.clone()),
            expect_settings: false,
            expect_guide: true,
            expect_menu: false,
        },
        LayoutCase {
            name: "streaming-center",
            phase: open_phase(
                sample_devices(),
                Some("cam-0"),
                center_adj,
                false,
                None,
                fx_no_cs,
                CameraStatus::Streaming,
                3,
                PermissionState::Granted,
            ),
            frame: Some(sample_px.clone()),
            expect_settings: false,
            expect_guide: true,
            expect_menu: false,
        },
        LayoutCase {
            name: "settings-open-center-stage",
            phase: open_phase(
                sample_devices(),
                Some("cam-0"),
                tuned_adj,
                true,
                None,
                fx_with_cs,
                CameraStatus::Streaming,
                4,
                PermissionState::Granted,
            ),
            frame: Some(sample_px.clone()),
            expect_settings: true,
            expect_guide: true,
            expect_menu: false,
        },
        LayoutCase {
            name: "settings-open-no-center-stage",
            phase: open_phase(
                sample_devices(),
                Some("cam-1"),
                default_adj,
                true,
                None,
                fx_no_cs,
                CameraStatus::Streaming,
                4,
                PermissionState::Granted,
            ),
            frame: Some(sample_px.clone()),
            expect_settings: true,
            expect_guide: false,
            expect_menu: false,
        },
        LayoutCase {
            name: "dropdown-device",
            phase: open_phase(
                sample_devices(),
                Some("cam-0"),
                default_adj,
                false,
                Some(CameraDropdown::Device),
                fx_with_cs,
                CameraStatus::Streaming,
                4,
                PermissionState::Granted,
            ),
            frame: Some(sample_px.clone()),
            expect_settings: false,
            expect_guide: false,
            expect_menu: true,
        },
        LayoutCase {
            name: "dropdown-guide",
            phase: open_phase(
                sample_devices(),
                Some("cam-0"),
                tuned_adj,
                true,
                Some(CameraDropdown::Guide),
                fx_with_cs,
                CameraStatus::Streaming,
                4,
                PermissionState::Granted,
            ),
            frame: Some(sample_px.clone()),
            expect_settings: true,
            expect_guide: true,
            expect_menu: true,
        },
        LayoutCase {
            name: "dropdown-rotation",
            phase: open_phase(
                sample_devices(),
                Some("cam-0"),
                tuned_adj,
                true,
                Some(CameraDropdown::Rotation),
                fx_with_cs,
                CameraStatus::Streaming,
                4,
                PermissionState::Granted,
            ),
            frame: Some(sample_px),
            expect_settings: true,
            expect_guide: true,
            expect_menu: true,
        },
        LayoutCase {
            name: "error",
            phase: open_phase(
                sample_devices(),
                Some("cam-0"),
                CameraAdjustments {
                    mirrored: false,
                    ..default_adj
                },
                false,
                None,
                fx_no_cs,
                CameraStatus::Error("Camera disconnected".to_owned()),
                0,
                PermissionState::Granted,
            ),
            frame: None,
            expect_settings: false,
            expect_guide: false,
            expect_menu: false,
        },
    ];

    for (theme_name, tokens) in [("dark", dark_tokens()), ("light", light_tokens()?)] {
        for case in &cases {
            let LayoutCase {
                name: case_name,
                phase,
                frame,
                expect_settings,
                expect_guide,
                expect_menu,
            } = case;
            let mut rt = Runtime::new(
                CamRenderState {
                    phase: phase.clone(),
                    tokens,
                    frame: frame.clone(),
                },
                cam_view,
                (VIEW_W, VIEW_H),
                Env::new(true, SCALE),
            );
            rt.transparent = true;
            attach_text(&mut rt.text.atlas);
            rt.settle_all();
            let _ = rt.frame(0.0);
            let els = rt.elements();
            let surface = find_by_key(&els, "camera.surface").ok_or_else(|| {
                Failure::assert(
                    "camera-surface-missing",
                    format!("{theme_name}/{case_name}"),
                )
            })?;
            assert_true(
                (surface.rect[2] - CAMERA_WIDTH).abs() <= 1.0,
                "camera-surface-width",
                format!("{theme_name}/{case_name}: w={}", surface.rect[2]),
            )?;
            let vp = find_by_key(&els, "camera.viewport").ok_or_else(|| {
                Failure::assert(
                    "camera-viewport-missing",
                    format!("{theme_name}/{case_name}"),
                )
            })?;
            assert_true(
                vp.rect[2] <= surface.rect[2] && vp.rect[3] > 300.0,
                "camera-viewport-bounds",
                format!("{theme_name}/{case_name}: {}x{}", vp.rect[2], vp.rect[3]),
            )?;
            if *expect_settings {
                let panel = find_by_key(&els, "camera.settings.panel").ok_or_else(|| {
                    Failure::assert(
                        "camera-settings-panel-missing",
                        format!("{theme_name}/{case_name}"),
                    )
                })?;
                assert_true(
                    panel.rect[2] <= surface.rect[2] + 0.5
                        && panel.rect[1] + panel.rect[3] <= surface.rect[1] + surface.rect[3] + 0.5,
                    "camera-settings-panel-contained",
                    format!("{theme_name}/{case_name}: {:?}", panel.rect),
                )?;
            }
            if *expect_menu {
                let popup = find_by_key(&els, "camera.menu.popup").ok_or_else(|| {
                    Failure::assert("camera-menu-missing", format!("{theme_name}/{case_name}"))
                })?;
                assert_true(
                    popup.rect[2] > 60.0
                        && popup.rect[3] > 40.0
                        && popup.rect[0].is_finite()
                        && popup.rect[1].is_finite(),
                    "camera-menu-bounds",
                    format!("{theme_name}/{case_name}: {:?}", popup.rect),
                )?;
            }
            assert_true(
                find_by_key(&els, "camera.guide.overlay").is_some() == *expect_guide,
                "camera-guide-overlay",
                format!("{theme_name}/{case_name}: expected={expect_guide}"),
            )?;
            for el in &els {
                if el.text_cut {
                    return Err(Failure::assert(
                        "camera-text-cut",
                        format!("{theme_name}/{case_name}: key={:?}", el.key),
                    ));
                }
            }
        }
    }
    Ok(())
}
