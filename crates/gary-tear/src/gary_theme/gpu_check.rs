//! Offscreen Metal GPU pixel checks for `gary-theme` (artwork, fallback stripes, border, dots,
//! open & move mid-spring checks, full stride-1 tight-pad bleed scan, hidden alpha == 0).

use std::collections::BTreeMap;

use gary_theme::{
    CAPTION_DOT_KEYS, CAPTION_PILL_KEY, NamedPalette, ThemePickerEvent, ThemePickerState, card_key,
    compute_layout, parse_hex_rgb, render_theme_picker,
};
use gary_ui::ThemeTokens;
use rune::render::cpu_boot::attach_text;
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{El, ElementInfo, Env, Pixels, Runtime};
use tear_host::Failure;

use crate::ui_check::dark_tokens;

const VW: f32 = 1512.0;
const VH: f32 = 982.0;
const SCALE: f32 = 2.0;
const BLEED_PAD_PT: f32 = 2.0;

struct GpuThemeState {
    picker: ThemePickerState,
    catalog: Vec<NamedPalette>,
    tokens: ThemeTokens,
    previews: BTreeMap<String, Pixels>,
}

fn view(s: &GpuThemeState, _cx: &mut rune::Cx<GpuThemeState>) -> El {
    let layout = compute_layout(VW, VH);
    render_theme_picker(&s.picker, &s.catalog, &s.tokens, &layout, &s.previews)
}

fn px_at(buf: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
    let off = (y * w + x) * 4;
    [buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]
}

fn dist(a: [u8; 4], b: [u8; 3]) -> i32 {
    (i32::from(a[0]) - i32::from(b[0])).abs()
        + (i32::from(a[1]) - i32::from(b[1])).abs()
        + (i32::from(a[2]) - i32::from(b[2])).abs()
}

fn chroma(px: [u8; 4]) -> u8 {
    let max_c = px[0].max(px[1]).max(px[2]);
    let min_c = px[0].min(px[1]).min(px[2]);
    max_c.saturating_sub(min_c)
}

fn find_key<'a>(els: &'a [ElementInfo], key: &str) -> Option<&'a ElementInfo> {
    els.iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
}

fn make_solid_preview(rgb: [u8; 3]) -> Pixels {
    let mut rgba = Vec::with_capacity(64 * 64 * 4);
    for _ in 0..(64 * 64) {
        rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
    }
    Pixels::from_rgba(64, 64, rgba)
}

fn allowed_surface_rects(els: &[ElementInfo]) -> Vec<[f32; 4]> {
    els.iter()
        .filter(|e| {
            !e.exiting
                && e.key
                    .as_deref()
                    .is_some_and(|k| k.starts_with("theme.card.") || k == CAPTION_PILL_KEY)
        })
        .map(|e| e.rect)
        .collect()
}

/// Scans every rendered pixel at stride 1 with a tight `BLEED_PAD_PT` margin.
/// Outside cards and the caption pill, only transparent background and grayscale drop shadows
/// are permitted — catching rogue bleed from both preview `Pixels` and 8-stripe fallback cards.
fn assert_no_rogue_bleed(
    buf: &[u8],
    pw: usize,
    ph: usize,
    els: &[ElementInfo],
    phase: &str,
) -> Result<(), Failure> {
    let rects = allowed_surface_rects(els);
    let pad = BLEED_PAD_PT * SCALE;
    let mut rogue = 0usize;
    let mut first_rogue: Option<(usize, usize, [u8; 4])> = None;
    for y in 0..ph {
        let fy = y as f32;
        for x in 0..pw {
            let px = px_at(buf, pw, x, y);
            let is_rogue_pixel = px[3] >= 200 || (chroma(px) >= 18 && px[3] >= 12);
            if !is_rogue_pixel {
                continue;
            }
            let fx = x as f32;
            let inside = rects.iter().any(|r| {
                fx >= r[0] * SCALE - pad
                    && fx <= (r[0] + r[2]) * SCALE + pad
                    && fy >= r[1] * SCALE - pad
                    && fy <= (r[1] + r[3]) * SCALE + pad
            });
            if !inside {
                rogue += 1;
                if first_rogue.is_none() {
                    first_rogue = Some((x, y, px));
                }
            }
        }
    }
    if rogue > 0 {
        return Err(Failure::assert(
            "theme-gpu-bleed",
            format!(
                "{phase}: found {rogue} rogue pixels outside card/pill rects (first={first_rogue:?})"
            ),
        ));
    }
    Ok(())
}

pub(super) fn check_gpu_suite(catalog: &[NamedPalette]) -> Result<(), Failure> {
    let gpu = Gpu::headless();
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let pw = (VW * SCALE) as u32;
    let ph = (VH * SCALE) as u32;
    let target = Offscreen::new(&gpu.device, pw, ph);

    let mut previews = BTreeMap::new();
    // Give the selected theme a bright teal preview; leave others on 8-stripe fallback.
    let preview_rgb = [40, 190, 175];
    previews.insert(catalog[0].id.clone(), make_solid_preview(preview_rgb));

    let mut rt = Runtime::new(
        GpuThemeState {
            picker: ThemePickerState::new(catalog[0].id.clone()),
            catalog: catalog.to_vec(),
            tokens: dark_tokens(),
            previews,
        },
        view,
        (VW, VH),
        Env::new(true, SCALE),
    );
    rt.transparent = true;
    attach_text(&mut rt.text.atlas);

    // 1. Hidden canvas must be completely transparent (alpha == 0).
    rt.settle_all();
    let _ = rt.frame(0.0);
    renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
    let hidden_buf = target.read(&gpu.device);
    if hidden_buf.as_chunks::<4>().0.iter().any(|px| px[3] != 0) {
        return Err(Failure::assert(
            "theme-gpu-hidden-not-transparent",
            "hidden theme switcher painted non-zero alpha pixels",
        ));
    }

    // 2. Open mid-spring frame: assert rendered deck pixels exist and zero rogue bleed.
    let prev = std::mem::replace(&mut rt.state.picker, ThemePickerState::new(String::new()));
    (rt.state.picker, _) = prev.step(ThemePickerEvent::Open, catalog);
    rt.invalidate();
    let _ = rt.frame(1.0 / 60.0);
    renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
    let mid_buf = target.read(&gpu.device);
    let mid_els = rt.elements();
    let mid_center_key = card_key(&catalog[0].id);
    let mid_center = find_key(&mid_els, &mid_center_key).ok_or_else(|| {
        Failure::assert("theme-gpu-open-mid-missing-center", "missing center card")
    })?;
    let mcx = ((mid_center.rect[0] + mid_center.rect[2] * 0.5) * SCALE) as usize;
    let mcy = ((mid_center.rect[1] + mid_center.rect[3] * 0.5) * SCALE) as usize;
    let mid_px = px_at(&mid_buf, pw as usize, mcx, mcy);
    let alpha = i32::from(mid_px[3]);
    let expected_premul = [
        f32::from(preview_rgb[0]) * (f32::from(mid_px[3]) / 255.0),
        f32::from(preview_rgb[1]) * (f32::from(mid_px[3]) / 255.0),
        f32::from(preview_rgb[2]) * (f32::from(mid_px[3]) / 255.0),
    ];
    let premul_err = (f32::from(mid_px[0]) - expected_premul[0]).abs()
        + (f32::from(mid_px[1]) - expected_premul[1]).abs()
        + (f32::from(mid_px[2]) - expected_premul[2]).abs();
    if alpha <= 0 || alpha >= 255 || premul_err > 12.0 {
        return Err(Failure::assert(
            "theme-gpu-open-mid-preview-pixels",
            format!(
                "open mid-spring expected animating premul preview {preview_rgb:?} at ({mcx},{mcy}), got {mid_px:?} (premul_err={premul_err:.1})"
            ),
        ));
    }
    assert_no_rogue_bleed(&mid_buf, pw as usize, ph as usize, &mid_els, "open-mid")?;

    // 3. Open & settle: verify preview pixels, 8-stripe fallback card, 2.5pt border, and all 6 dots.
    rt.settle_all();
    let _ = rt.frame(0.0);
    renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
    let buf = target.read(&gpu.device);
    let els = rt.elements();
    assert_no_rogue_bleed(&buf, pw as usize, ph as usize, &els, "open-settled")?;

    let center_key = card_key(&catalog[0].id);
    let center = find_key(&els, &center_key)
        .ok_or_else(|| Failure::assert("theme-gpu-missing-center", "missing center card"))?;
    let cx = ((center.rect[0] + center.rect[2] * 0.5) * SCALE) as usize;
    let cy = ((center.rect[1] + center.rect[3] * 0.5) * SCALE) as usize;
    let center_px = px_at(&buf, pw as usize, cx, cy);
    if dist(center_px, preview_rgb) > 40 {
        return Err(Failure::assert(
            "theme-gpu-preview-pixels",
            format!("expected preview {preview_rgb:?} at ({cx},{cy}), got {center_px:?}"),
        ));
    }

    // Verify flanking fallback card (catalog[1]) renders non-empty opaque stripe pixels.
    let neighbor_key = card_key(&catalog[1].id);
    let neighbor = find_key(&els, &neighbor_key).ok_or_else(|| {
        Failure::assert(
            "theme-gpu-missing-neighbor",
            "missing fallback neighbor card",
        )
    })?;
    let nx = ((neighbor.rect[0] + neighbor.rect[2] * 0.5) * SCALE) as usize;
    let ny = ((neighbor.rect[1] + neighbor.rect[3] * 0.5) * SCALE) as usize;
    let neighbor_px = px_at(&buf, pw as usize, nx, ny);
    if neighbor_px[3] < 200 {
        return Err(Failure::assert(
            "theme-gpu-fallback-empty",
            format!("expected opaque fallback stripe at ({nx},{ny}), got {neighbor_px:?}"),
        ));
    }

    // Check accent border along top center edge of the selected card.
    if let Some(accent_rgb) = catalog[0].hex("accent").and_then(parse_hex_rgb) {
        let bx = ((center.rect[0] + center.rect[2] * 0.5) * SCALE) as usize;
        let by0 = ((center.rect[1].max(0.0) * SCALE) as usize).min(ph as usize - 1);
        let found_accent = (by0..(by0 + (5.0 * SCALE) as usize).min(ph as usize))
            .any(|y| dist(px_at(&buf, pw as usize, bx, y), accent_rgb) <= 55);
        if !found_accent {
            return Err(Failure::assert(
                "theme-gpu-accent-border",
                format!("expected accent border near {accent_rgb:?} along top of {center_key}"),
            ));
        }
    }

    // Check all 6 caption swatch dot colors.
    let dot_keys = ["red", "yellow", "green", "cyan", "blue", "magenta"];
    for (idx, pkey) in dot_keys.iter().enumerate() {
        let dot = find_key(&els, CAPTION_DOT_KEYS[idx]).ok_or_else(|| {
            Failure::assert("theme-gpu-dot-missing", format!("missing dot {idx}"))
        })?;
        let dx = ((dot.rect[0] + dot.rect[2] * 0.5) * SCALE) as usize;
        let dy = ((dot.rect[1] + dot.rect[3] * 0.5) * SCALE) as usize;
        let want = catalog[0]
            .hex(pkey)
            .and_then(parse_hex_rgb)
            .ok_or_else(|| Failure::assert("theme-gpu-dot-hex", format!("missing {pkey}")))?;
        let got = px_at(&buf, pw as usize, dx, dy);
        if dist(got, want) > 55 {
            return Err(Failure::assert(
                "theme-gpu-dot-color",
                format!("dot {pkey} at ({dx},{dy}): expected near {want:?}, got {got:?}"),
            ));
        }
    }

    // 4. Move mid-spring frame: full stride-1 tight-pad bleed scan across preview + 8-stripe cards.
    let prev = std::mem::replace(&mut rt.state.picker, ThemePickerState::new(String::new()));
    (rt.state.picker, _) = prev.step(ThemePickerEvent::Move(1), catalog);
    rt.invalidate();
    let _ = rt.frame(1.0 / 60.0);
    renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
    let move_buf = target.read(&gpu.device);
    let move_els = rt.elements();
    assert_no_rogue_bleed(&move_buf, pw as usize, ph as usize, &move_els, "move-mid")?;
    Ok(())
}
