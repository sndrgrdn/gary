//! Tinted Glass Rune view builder for the Camera Gary App.

mod settings;

use std::sync::Arc;

use gary_types::CameraResolution;
use gary_ui::{
    ActionHint, DropdownOption, GlassKind, ThemeTokens, action_footer, dropdown_menu,
    dropdown_trigger, glass_surface_with_kind, hairline,
};
use rune::{Align, Color, El, Pixels, Side, SurfaceFit, TextStyle, TxHandler, col, el, row, text};

use crate::image_ops::{CameraAdjustments, CameraOverlayGuide, CameraRotation};
use crate::state::{CameraDropdown, CameraFeedback, CameraPhase, CameraStatus};
use settings::{pill_button, render_settings_panel};

/// Default logical width of the Camera card in points.
pub const CAMERA_WIDTH: f32 = 640.0;

/// Logical 16:9 preview viewport width in points.
pub const CAMERA_VIEWPORT_W: f32 = 608.0;

/// Logical 16:9 preview viewport height in points.
pub const CAMERA_VIEWPORT_H: f32 = 342.0;

/// Transparent outer bleed margin reserved for Rune's drop shadow.
pub const CAMERA_SHADOW_PAD: f32 = 14.0;

/// Interactive actions dispatched from the Camera UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CameraUiAction {
    ToggleSettings,
    ToggleDropdown(CameraDropdown),
    CloseDropdown,
    SelectCamera(String),
    ToggleMirror,
    ToggleFlipVertical,
    SetRotation(CameraRotation),
    SetGuide(CameraOverlayGuide),
    StepZoom(i16),
    ResetAdjustments,
    SetResolution(CameraResolution),
    ToggleCenterStage,
    OpenVideoEffects,
    CopyPhoto,
    SavePhoto,
    RequestPermission,
    Retry,
}

/// Callback invoked when a user presses a Camera control.
pub type CameraActionFn = Arc<dyn Fn(CameraUiAction) + Send + Sync>;

fn action_handler(on_action: Option<&CameraActionFn>, action: CameraUiAction) -> Option<TxHandler> {
    let cb = on_action.map(Arc::clone)?;
    Some(TxHandler::any(move |_tx| cb(action.clone())))
}

/// Renders the Camera phase without outer shadow padding.
#[must_use]
pub fn render_camera(
    phase: &CameraPhase,
    frame: Option<&Pixels>,
    tokens: &ThemeTokens,
    on_action: Option<&CameraActionFn>,
) -> El {
    let CameraPhase::Open {
        devices,
        selected_device_id,
        adjustments,
        settings_open,
        open_dropdown,
        system_effects,
        status,
        feedback,
        ..
    } = phase
    else {
        return el().key("camera.hidden");
    };

    let active_name = devices
        .iter()
        .find(|d| Some(d.id.as_str()) == selected_device_id.as_deref())
        .or_else(|| devices.first())
        .map_or("No camera", |d| d.name.as_str());
    let live_dot_color = match status {
        CameraStatus::Streaming => tokens.good,
        CameraStatus::Starting => tokens.warn,
        CameraStatus::NeedsPermission | CameraStatus::NoDevices | CameraStatus::Error(_) => {
            tokens.fg_muted
        }
    };

    let device_pill = dropdown_trigger(
        tokens,
        "camera.device.pill",
        active_name,
        false,
        *open_dropdown == Some(CameraDropdown::Device),
        Some(185.0),
        if devices.is_empty() {
            None
        } else {
            action_handler(
                on_action,
                CameraUiAction::ToggleDropdown(CameraDropdown::Device),
            )
        },
    );

    let settings_pill = pill_button(
        "camera.settings.pill",
        "Settings",
        *settings_open,
        tokens,
        CameraUiAction::ToggleSettings,
        on_action,
    );
    let mirror_pill = pill_button(
        "camera.mirror.pill",
        if adjustments.mirrored {
            "Mirrored"
        } else {
            "Normal"
        },
        adjustments.mirrored,
        tokens,
        CameraUiAction::ToggleMirror,
        on_action,
    );

    let header = row()
        .key("camera.header")
        .w_full()
        .h(44.0)
        .px(16.0)
        .gap(8.0)
        .items_center()
        .child(
            el().key("camera.status.dot")
                .size(8.0, 8.0)
                .radius(9999.0)
                .fill(live_dot_color),
        )
        .child(
            text("Camera")
                .font(TextStyle::new(14.0, 600.0))
                .color(tokens.fg)
                .nowrap(),
        )
        .child(el().grow(1.0))
        .child(settings_pill)
        .child(mirror_pill)
        .child(device_pill);

    let viewport = render_viewport(status, frame, adjustments, tokens, on_action);
    let mut sections = vec![
        header,
        hairline(tokens),
        el().w_full().px(16.0).py(12.0).child(viewport),
    ];

    if *settings_open {
        sections.push(hairline(tokens));
        sections.push(render_settings_panel(
            adjustments,
            *open_dropdown,
            *system_effects,
            tokens,
            on_action,
        ));
    }

    if let Some(fb) = feedback {
        let (msg, color) = match fb {
            CameraFeedback::CopiedPhoto => ("Copied photo to clipboard".to_owned(), tokens.good),
            CameraFeedback::SavedPhoto(path) => (format!("Saved photo to {path}"), tokens.good),
            CameraFeedback::Error(err) => (err.clone(), tokens.bad),
        };
        sections.push(
            el().key("camera.feedback")
                .w_full()
                .px(16.0)
                .pb(10.0)
                .child(
                    text(msg)
                        .font(TextStyle::new(11.5, 500.0))
                        .color(color)
                        .nowrap()
                        .truncate(),
                ),
        );
    }

    let mut hints = vec![
        ActionHint::new("↩", "Copy"),
        ActionHint::new("⌘S", "Save"),
        ActionHint::new("M", "Mirror"),
        ActionHint::new("G", "Guide"),
        ActionHint::new("S", "Settings"),
    ];
    if devices.len() > 1 {
        hints.push(ActionHint::new("C", "Switch"));
    }
    hints.push(ActionHint::new("Esc", "Close"));
    sections.push(action_footer(tokens, &hints));

    glass_surface_with_kind(
        tokens,
        GlassKind::Glass,
        CAMERA_WIDTH,
        16.0,
        0.0,
        0.0,
        0.0,
        sections,
    )
    .key("camera.surface")
}

/// Renders the Camera card wrapped in [`CAMERA_SHADOW_PAD`] transparent outer bleed margin,
/// plus any active anchored Tinted Glass dropdown menu layered above it.
#[must_use]
pub fn render_camera_padded(
    phase: &CameraPhase,
    frame: Option<&Pixels>,
    tokens: &ThemeTokens,
    on_action: Option<&CameraActionFn>,
) -> El {
    let card = render_camera(phase, frame, tokens, on_action);
    let CameraPhase::Open {
        devices,
        selected_device_id,
        adjustments,
        open_dropdown,
        ..
    } = phase
    else {
        return card;
    };

    let mut root = el().px(CAMERA_SHADOW_PAD).py(CAMERA_SHADOW_PAD).child(card);

    if let Some(dd) = *open_dropdown {
        let mut scrim = el()
            .key("camera.menu.scrim")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full();
        if let Some(handler) = action_handler(on_action, CameraUiAction::CloseDropdown) {
            scrim = scrim.on_press(handler);
        }
        root = root.child(scrim);

        let popup = match dd {
            CameraDropdown::Device => {
                let keys: Vec<String> = (0..devices.len())
                    .map(|i| format!("camera.menu.device.{i}"))
                    .collect();
                let options: Vec<(DropdownOption<'_>, Option<TxHandler>)> = devices
                    .iter()
                    .zip(keys.iter())
                    .map(|(dev, key)| {
                        let selected = selected_device_id.as_deref() == Some(dev.id.as_str());
                        (
                            DropdownOption {
                                key: key.as_str(),
                                label: dev.name.as_str(),
                                selected,
                            },
                            action_handler(on_action, CameraUiAction::SelectCamera(dev.id.clone())),
                        )
                    })
                    .collect();
                dropdown_menu(
                    tokens,
                    "camera.menu.popup",
                    "camera.device.pill",
                    Side::Bottom,
                    Align::End,
                    220.0,
                    options,
                )
            }
            CameraDropdown::Guide => {
                let options = CameraOverlayGuide::ALL
                    .into_iter()
                    .map(|guide| {
                        let key = match guide {
                            CameraOverlayGuide::Off => "camera.menu.guide.off",
                            CameraOverlayGuide::Thirds => "camera.menu.guide.thirds",
                            CameraOverlayGuide::Center => "camera.menu.guide.center",
                        };
                        (
                            DropdownOption {
                                key,
                                label: guide.label(),
                                selected: adjustments.guide == guide,
                            },
                            action_handler(on_action, CameraUiAction::SetGuide(guide)),
                        )
                    })
                    .collect();
                dropdown_menu(
                    tokens,
                    "camera.menu.popup",
                    "camera.guide.btn",
                    Side::Bottom,
                    Align::Start,
                    140.0,
                    options,
                )
            }
            CameraDropdown::Rotation => {
                let options = CameraRotation::ALL
                    .into_iter()
                    .map(|rot| {
                        let key = match rot {
                            CameraRotation::Deg0 => "camera.menu.rot.0",
                            CameraRotation::Deg90 => "camera.menu.rot.90",
                            CameraRotation::Deg180 => "camera.menu.rot.180",
                            CameraRotation::Deg270 => "camera.menu.rot.270",
                        };
                        (
                            DropdownOption {
                                key,
                                label: rot.label(),
                                selected: adjustments.rotation == rot,
                            },
                            action_handler(on_action, CameraUiAction::SetRotation(rot)),
                        )
                    })
                    .collect();
                dropdown_menu(
                    tokens,
                    "camera.menu.popup",
                    "camera.rotate.btn",
                    Side::Bottom,
                    Align::Start,
                    120.0,
                    options,
                )
            }
        };
        root = root.child(popup);
    }

    root
}

fn render_viewport(
    status: &CameraStatus,
    frame: Option<&Pixels>,
    adjustments: &CameraAdjustments,
    tokens: &ThemeTokens,
    on_action: Option<&CameraActionFn>,
) -> El {
    let base = el()
        .key("camera.viewport")
        .size(CAMERA_VIEWPORT_W, CAMERA_VIEWPORT_H)
        .radius(10.0)
        .clip_rounded(10.0)
        .fill(Color::srgba_u8(12, 12, 16, 255))
        .border(1.0, tokens.border_subtle);

    let show_guide = matches!(status, CameraStatus::Streaming | CameraStatus::Starting)
        && adjustments.guide != CameraOverlayGuide::Off;

    match (status, frame) {
        (CameraStatus::Streaming, Some(px)) => {
            let mut img = el()
                .size(CAMERA_VIEWPORT_W, CAMERA_VIEWPORT_H)
                .pixels_fit(px, SurfaceFit::Fill);
            if show_guide {
                img = img.child(render_guide_overlay(adjustments.guide));
            }
            base.child(img)
        }
        (CameraStatus::Starting, _) | (CameraStatus::Streaming, None) => {
            let mut inner = el()
                .size(CAMERA_VIEWPORT_W, CAMERA_VIEWPORT_H)
                .center()
                .child(
                    text("Starting camera...")
                        .key("camera.status.starting")
                        .font(TextStyle::new(13.0, 500.0))
                        .color(Color::srgba_u8(220, 224, 232, 220))
                        .nowrap(),
                );
            if show_guide {
                inner = inner.child(render_guide_overlay(adjustments.guide));
            }
            base.child(inner)
        }
        (CameraStatus::NeedsPermission, _) => {
            let mut btn = el()
                .key("camera.permission.grant")
                .px(14.0)
                .h(32.0)
                .radius(8.0)
                .fill(tokens.accent.alpha(0.26))
                .border(1.0, tokens.accent.alpha(0.60))
                .center()
                .child(
                    text("Grant Camera Access")
                        .font(TextStyle::new(12.5, 600.0))
                        .color(Color::srgba_u8(245, 247, 250, 255))
                        .nowrap(),
                );
            if let Some(handler) = action_handler(on_action, CameraUiAction::RequestPermission) {
                btn = btn.on_press(handler);
            }
            base.center().child(
                col()
                    .gap(12.0)
                    .items_center()
                    .child(
                        text("Camera access is required for live preview.")
                            .font(TextStyle::new(13.0, 500.0))
                            .color(Color::srgba_u8(220, 224, 232, 230))
                            .nowrap(),
                    )
                    .child(btn),
            )
        }
        (CameraStatus::NoDevices, _) => base.center().child(
            text("No camera detected. Connect a webcam and retry.")
                .key("camera.status.empty")
                .font(TextStyle::new(13.0, 500.0))
                .color(Color::srgba_u8(220, 224, 232, 220))
                .nowrap(),
        ),
        (CameraStatus::Error(err), _) => {
            let mut retry = el()
                .key("camera.retry")
                .px(12.0)
                .h(28.0)
                .radius(7.0)
                .fill(tokens.hover)
                .border(1.0, tokens.border_subtle)
                .center()
                .child(
                    text("Retry")
                        .font(TextStyle::new(12.0, 600.0))
                        .color(Color::srgba_u8(240, 242, 246, 255))
                        .nowrap(),
                );
            if let Some(handler) = action_handler(on_action, CameraUiAction::Retry) {
                retry = retry.on_press(handler);
            }
            base.center().child(
                col()
                    .gap(10.0)
                    .items_center()
                    .px(24.0)
                    .child(
                        text(err)
                            .font(TextStyle::new(12.5, 500.0))
                            .color(tokens.bad)
                            .nowrap()
                            .truncate(),
                    )
                    .child(retry),
            )
        }
    }
}

fn render_guide_overlay(guide: CameraOverlayGuide) -> El {
    let line_color = Color::srgba_u8(255, 255, 255, 115);
    let mut layer = el()
        .key("camera.guide.overlay")
        .absolute(0.0, 0.0)
        .size(CAMERA_VIEWPORT_W, CAMERA_VIEWPORT_H);
    match guide {
        CameraOverlayGuide::Off => layer,
        CameraOverlayGuide::Thirds => {
            let x1 = (CAMERA_VIEWPORT_W / 3.0).round();
            let x2 = (CAMERA_VIEWPORT_W * 2.0 / 3.0).round();
            let y1 = (CAMERA_VIEWPORT_H / 3.0).round();
            let y2 = (CAMERA_VIEWPORT_H * 2.0 / 3.0).round();
            layer = layer
                .child(
                    el().absolute(x1, 0.0)
                        .size(1.0, CAMERA_VIEWPORT_H)
                        .fill(line_color),
                )
                .child(
                    el().absolute(x2, 0.0)
                        .size(1.0, CAMERA_VIEWPORT_H)
                        .fill(line_color),
                )
                .child(
                    el().absolute(0.0, y1)
                        .size(CAMERA_VIEWPORT_W, 1.0)
                        .fill(line_color),
                )
                .child(
                    el().absolute(0.0, y2)
                        .size(CAMERA_VIEWPORT_W, 1.0)
                        .fill(line_color),
                );
            layer
        }
        CameraOverlayGuide::Center => {
            let cx = (CAMERA_VIEWPORT_W * 0.5).round();
            let cy = (CAMERA_VIEWPORT_H * 0.5).round();
            let inset_x = (CAMERA_VIEWPORT_W * 0.1).round();
            let inset_y = (CAMERA_VIEWPORT_H * 0.1).round();
            layer
                .child(
                    el().absolute(cx - 14.0, cy)
                        .size(28.0, 1.0)
                        .fill(line_color),
                )
                .child(
                    el().absolute(cx, cy - 14.0)
                        .size(1.0, 28.0)
                        .fill(line_color),
                )
                .child(
                    el().absolute(inset_x, inset_y)
                        .size(
                            CAMERA_VIEWPORT_W - inset_x * 2.0,
                            CAMERA_VIEWPORT_H - inset_y * 2.0,
                        )
                        .radius(6.0)
                        .border(1.0, Color::srgba_u8(255, 255, 255, 65)),
                )
        }
    }
}
