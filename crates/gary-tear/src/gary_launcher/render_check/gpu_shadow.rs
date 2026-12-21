//! Offscreen Metal drop-shadow cutout, tight-edge bleed, and glass-interior assertions.

use std::collections::BTreeMap;

use gary_launcher::{
    LAUNCHER_SHADOW_PAD, LAUNCHER_WIDTH, LauncherPhase, SEARCH_BAR_HEIGHT, render_launcher_padded,
};
use gary_ui::ThemeTokens;
use rune::render::cpu_boot::attach_text;
use rune::render::{Gpu, Offscreen, Renderer};
use rune::{ElementInfo, Env, Runtime, SystemMaterial, col, el};
use tear_host::Failure;

use super::super::SCALE;
use super::super::assert_true;
use super::{GpuState, PxRect, color_dist, pixel_at};

pub(super) fn check_outer_shadow_pixels(
    buf: &[u8],
    width: usize,
    height: usize,
    surface: &ElementInfo,
    step_name: &str,
) -> Result<(), Failure> {
    let card = PxRect::from_pt(surface.rect, 0);
    let mut max_shadow_alpha = 0u8;
    let sample_y0 = (card.y1 + 1).max(0);
    let sample_y1 = (card.y1 + 18).min(height as i32);
    for y in sample_y0..sample_y1 {
        for x in (card.x0 + 40)..(card.x1 - 40) {
            if let Some(px) = pixel_at(buf, width, x, y) {
                max_shadow_alpha = max_shadow_alpha.max(px[3]);
            }
        }
    }
    assert_true(
        max_shadow_alpha >= 4,
        "gpu-outer-shadow-visible",
        format!(
            "{step_name}: expected non-zero shadow alpha below card rect {:?}, got max alpha {max_shadow_alpha}",
            surface.rect
        ),
    )?;
    for (label, rx, ry) in [
        ("top-left-corner", 0, 0),
        ("top-right-corner", width as i32 - 1, 0),
        ("far-left-mid", 0, (card.y0 + card.y1) / 2),
        ("far-right-mid", width as i32 - 1, (card.y0 + card.y1) / 2),
    ] {
        if let Some(px) = pixel_at(buf, width, rx, ry) {
            assert_true(
                px[3] <= 2,
                "gpu-shadow-margin-clean",
                format!(
                    "{step_name}: outer edge {label} ({rx},{ry}) leaked alpha={}",
                    px[3]
                ),
            )?;
        }
    }
    Ok(())
}

pub(super) fn check_shadow_hole_and_interior(
    buf: &[u8],
    width: usize,
    rt: &Runtime<GpuState>,
    surface: &ElementInfo,
    step_name: &str,
) -> Result<(), Failure> {
    let shadows: Vec<_> = rt
        .instances()
        .iter()
        .filter(|inst| (inst.params[1] - 1.0).abs() < 0.1 && inst.params[2] > 0.5)
        .collect();
    assert_true(
        !shadows.is_empty(),
        "gpu-shadow-present",
        format!("{step_name}: missing outer KIND_SHADOW instance"),
    )?;
    for inst in shadows {
        assert_true(
            inst.uv[2] > 1.0 && inst.uv[3] > 1.0,
            "gpu-shadow-hole-present",
            format!(
                "{step_name}: KIND_SHADOW instance missing interior cutout hole (uv={:?})",
                inst.uv
            ),
        )?;
    }
    if matches!(&rt.state.phase, LauncherPhase::Open { query, .. } if query == "   ") {
        let sx = ((surface.rect[0] + surface.rect[2] - 40.0) * SCALE).round() as i32;
        let sy = ((surface.rect[1] + surface.rect[3] * 0.5) * SCALE).round() as i32;
        let px = pixel_at(buf, width, sx, sy)
            .ok_or_else(|| Failure::assert("gpu-glass-interior-oob", step_name))?;
        assert_true(
            px[3] >= 170,
            "gpu-glass-interior-alpha",
            format!("{step_name}: glass interior pixel unexpectedly transparent: {px:?}"),
        )?;
    }
    Ok(())
}

pub(super) fn check_tight_canvas_edges(
    gpu: &Gpu,
    renderer: &mut Renderer,
    tokens: &ThemeTokens,
    phase: &LauncherPhase,
    card_h: f32,
    step_name: &str,
) -> Result<(), Failure> {
    let tight_w = LAUNCHER_WIDTH + LAUNCHER_SHADOW_PAD * 2.0;
    let tight_h = card_h + LAUNCHER_SHADOW_PAD * 2.0;
    let target = Offscreen::new(
        &gpu.device,
        (tight_w * SCALE).ceil() as u32,
        (tight_h * SCALE).ceil() as u32,
    );
    let mut rt = Runtime::new(
        GpuState {
            phase: phase.clone(),
            pending_phase: None,
            tokens: *tokens,
            icons: BTreeMap::new(),
        },
        |state, _cx| {
            col()
                .w_full()
                .h_full()
                .items_start()
                .child(render_launcher_padded(
                    &state.phase,
                    &state.tokens,
                    &state.icons,
                    None,
                ))
        },
        (tight_w, tight_h),
        Env::new(true, SCALE),
    );
    rt.transparent = true;
    attach_text(&mut rt.text.atlas);
    rt.settle_all();
    let _ = rt.frame(0.0);
    renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
    let buf = target.read(&gpu.device);
    let w = target.width as usize;
    let h = target.height as usize;
    for x in 0..w as i32 {
        for (edge, y) in [("top", 0), ("bottom", h as i32 - 1)] {
            if let Some(px) = pixel_at(&buf, w, x, y) {
                assert_true(
                    px[3] == 0,
                    "gpu-tight-shadow-edge-clean",
                    format!(
                        "{step_name}: {edge} edge ({x},{y}) leaked shadow alpha={}",
                        px[3]
                    ),
                )?;
            }
        }
    }
    for y in 0..h as i32 {
        for (edge, x) in [("left", 0), ("right", w as i32 - 1)] {
            if let Some(px) = pixel_at(&buf, w, x, y) {
                assert_true(
                    px[3] == 0,
                    "gpu-tight-shadow-edge-clean",
                    format!(
                        "{step_name}: {edge} edge ({x},{y}) leaked shadow alpha={}",
                        px[3]
                    ),
                )?;
            }
        }
    }
    Ok(())
}

pub(super) fn check_glass_interior_shadow_neutral(
    gpu: &Gpu,
    renderer: &mut Renderer,
    tokens: &ThemeTokens,
    phase: &LauncherPhase,
    step_name: &str,
) -> Result<(), Failure> {
    let tight_w = LAUNCHER_WIDTH + LAUNCHER_SHADOW_PAD * 2.0;
    let tight_h = SEARCH_BAR_HEIGHT + LAUNCHER_SHADOW_PAD * 2.0;
    let target = Offscreen::new(
        &gpu.device,
        (tight_w * SCALE).ceil() as u32,
        (tight_h * SCALE).ceil() as u32,
    );
    let mut rt_shadow = Runtime::new(
        GpuState {
            phase: phase.clone(),
            pending_phase: None,
            tokens: *tokens,
            icons: BTreeMap::new(),
        },
        |state, _cx| {
            col()
                .w_full()
                .h_full()
                .items_start()
                .child(render_launcher_padded(
                    &state.phase,
                    &state.tokens,
                    &state.icons,
                    None,
                ))
        },
        (tight_w, tight_h),
        Env::new(true, SCALE),
    );
    rt_shadow.transparent = true;
    attach_text(&mut rt_shadow.text.atlas);
    rt_shadow.settle_all();
    let _ = rt_shadow.frame(0.0);
    renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt_shadow);
    let with_shadow = target.read(&gpu.device);

    let (top, bottom) = tokens.glass_gradient();
    let mut rt_bare = Runtime::new(
        (top, bottom),
        |&(t, b), _cx| {
            let inner = el()
                .system_material(SystemMaterial::Glass)
                .w(LAUNCHER_WIDTH)
                .radius(16.0)
                .clip_rounded(16.0)
                .child(
                    col()
                        .w(LAUNCHER_WIDTH)
                        .h(SEARCH_BAR_HEIGHT)
                        .radius(16.0)
                        .linear_gradient(180_f32.to_radians(), [(0.0, t), (1.0, b)]),
                );
            col().w_full().h_full().items_start().child(
                el().px(LAUNCHER_SHADOW_PAD)
                    .py(LAUNCHER_SHADOW_PAD)
                    .child(inner),
            )
        },
        (tight_w, tight_h),
        Env::new(true, SCALE),
    );
    rt_bare.transparent = true;
    rt_bare.settle_all();
    let _ = rt_bare.frame(0.0);
    renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt_bare);
    let without_shadow = target.read(&gpu.device);

    let w = target.width as usize;
    let sx = ((LAUNCHER_SHADOW_PAD + LAUNCHER_WIDTH - 40.0) * SCALE).round() as i32;
    let sy = ((LAUNCHER_SHADOW_PAD + SEARCH_BAR_HEIGHT * 0.5) * SCALE).round() as i32;
    let a = pixel_at(&with_shadow, w, sx, sy)
        .ok_or_else(|| Failure::assert("gpu-shadow-diff-oob", step_name))?;
    let b = pixel_at(&without_shadow, w, sx, sy)
        .ok_or_else(|| Failure::assert("gpu-shadow-diff-oob", step_name))?;
    let diff = color_dist(a, [b[0], b[1], b[2]]) + (i32::from(a[3]) - i32::from(b[3])).abs();
    assert_true(
        diff <= 4,
        "gpu-glass-interior-unmodified-by-shadow",
        format!(
            "{step_name}: shadow darkened glass interior (with={a:?} vs without={b:?}, diff={diff})"
        ),
    )
}
