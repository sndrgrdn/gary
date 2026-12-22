//! Collapsible native AVFoundation and preview/photo adjustment drawer for Gary Camera.

use gary_types::{CameraResolution, CameraSystemEffects};
use gary_ui::{ThemeTokens, dropdown_trigger};
use rune::{Cursor, El, TextStyle, col, el, row, text};

use super::{CameraActionFn, CameraUiAction, action_handler};
use crate::image_ops::{CameraAdjustments, CameraOverlayGuide, CameraRotation};
use crate::state::CameraDropdown;

const ZOOM_STEP: i16 = 25;

pub(super) fn pill_button(
    key: &str,
    label: &str,
    active: bool,
    tokens: &ThemeTokens,
    action: CameraUiAction,
    on_action: Option<&CameraActionFn>,
) -> El {
    let mut btn = el()
        .key(key)
        .px(8.0)
        .h(24.0)
        .radius(6.0)
        .shrink_by(0.0)
        .fill(if active {
            tokens.accent.alpha(0.20)
        } else {
            tokens.hover
        })
        .border(
            1.0,
            if active {
                tokens.accent.alpha(0.50)
            } else {
                tokens.border_subtle
            },
        )
        .center()
        .child(
            text(label)
                .font(TextStyle::new(11.0, 500.0).features("'tnum' 1"))
                .color(if active {
                    tokens.fg
                } else {
                    tokens.fg_secondary
                })
                .nowrap(),
        );
    if let Some(handler) = action_handler(on_action, action) {
        btn = btn
            .hover(if active {
                tokens.accent.alpha(0.28)
            } else {
                tokens.press
            })
            .cursor(Cursor::Pointer)
            .on_press(handler);
    }
    btn
}

fn step_btn(
    key: &str,
    glyph: &str,
    tokens: &ThemeTokens,
    action: CameraUiAction,
    on_action: Option<&CameraActionFn>,
) -> El {
    let mut btn = el()
        .key(key)
        .size(20.0, 20.0)
        .radius(5.0)
        .shrink_by(0.0)
        .fill(tokens.hover)
        .border(1.0, tokens.border_subtle)
        .center()
        .child(
            text(glyph)
                .font(TextStyle::new(12.0, 600.0))
                .color(tokens.fg_secondary)
                .nowrap(),
        );
    if let Some(handler) = action_handler(on_action, action) {
        btn = btn
            .hover(tokens.press)
            .cursor(Cursor::Pointer)
            .on_press(handler);
    }
    btn
}

pub(super) fn render_settings_panel(
    adj: &CameraAdjustments,
    open_dropdown: Option<CameraDropdown>,
    effects: CameraSystemEffects,
    tokens: &ThemeTokens,
    on_action: Option<&CameraActionFn>,
) -> El {
    let effects_active = effects.portrait_enabled || effects.studio_light_enabled;
    let mut native_row = row().w_full().gap(6.0).items_center().child(pill_button(
        "camera.effects.btn",
        "Video Effects",
        effects_active,
        tokens,
        CameraUiAction::OpenVideoEffects,
        on_action,
    ));
    if effects.center_stage_supported {
        native_row = native_row.child(pill_button(
            "camera.center_stage.btn",
            "Center Stage",
            effects.center_stage_enabled,
            tokens,
            CameraUiAction::ToggleCenterStage,
            on_action,
        ));
    }
    native_row = native_row.child(el().grow(1.0));
    let mut res_group = row().gap(4.0).items_center().shrink_by(0.0);
    for res in CameraResolution::ALL {
        let key = match res {
            CameraResolution::Hd720 => "camera.res.720",
            CameraResolution::Hd1080 => "camera.res.1080",
            CameraResolution::Uhd4k => "camera.res.4k",
        };
        res_group = res_group.child(pill_button(
            key,
            res.label(),
            adj.resolution == res,
            tokens,
            CameraUiAction::SetResolution(res),
            on_action,
        ));
    }
    native_row = native_row.child(res_group);

    let zoom_label = format!("{:.2}x", f32::from(adj.zoom_pct) / 100.0);
    let guide_label = format!("Guide: {}", adj.guide.label());
    let rot_label = format!("Rotate: {}", adj.rotation.label());
    let framing_row = row()
        .w_full()
        .gap(6.0)
        .items_center()
        .child(dropdown_trigger(
            tokens,
            "camera.guide.btn",
            &guide_label,
            !matches!(adj.guide, CameraOverlayGuide::Off),
            open_dropdown == Some(CameraDropdown::Guide),
            None,
            action_handler(
                on_action,
                CameraUiAction::ToggleDropdown(CameraDropdown::Guide),
            ),
        ))
        .child(pill_button(
            "camera.flipv.btn",
            "Flip V",
            adj.flip_vertical,
            tokens,
            CameraUiAction::ToggleFlipVertical,
            on_action,
        ))
        .child(dropdown_trigger(
            tokens,
            "camera.rotate.btn",
            &rot_label,
            !matches!(adj.rotation, CameraRotation::Deg0),
            open_dropdown == Some(CameraDropdown::Rotation),
            None,
            action_handler(
                on_action,
                CameraUiAction::ToggleDropdown(CameraDropdown::Rotation),
            ),
        ))
        .child(el().grow(1.0))
        .child(
            row()
                .h(24.0)
                .px(4.0)
                .gap(4.0)
                .radius(6.0)
                .fill(tokens.hover)
                .border(1.0, tokens.border_subtle)
                .items_center()
                .shrink_by(0.0)
                .child(step_btn(
                    "camera.zoom.dec",
                    "−",
                    tokens,
                    CameraUiAction::StepZoom(-ZOOM_STEP),
                    on_action,
                ))
                .child(
                    el().w(42.0).center().child(
                        text(zoom_label)
                            .key("camera.zoom.value")
                            .font(TextStyle::new(11.0, 500.0).features("'tnum' 1"))
                            .color(tokens.fg)
                            .nowrap(),
                    ),
                )
                .child(step_btn(
                    "camera.zoom.inc",
                    "+",
                    tokens,
                    CameraUiAction::StepZoom(ZOOM_STEP),
                    on_action,
                )),
        )
        .child(pill_button(
            "camera.reset.btn",
            "Reset",
            !adj.is_default_look(),
            tokens,
            CameraUiAction::ResetAdjustments,
            on_action,
        ));

    col()
        .key("camera.settings.panel")
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .child(native_row)
        .child(framing_row)
}
