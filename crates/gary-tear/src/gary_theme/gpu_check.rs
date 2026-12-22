//! Offscreen Metal GPU pixel checks for `gary-theme` (virtual wallpaper backdrop, cross-theme
//! switch, card artwork, fallback stripes, border, dots, zero card-preview bleed, hidden alpha == 0).

use std::collections::BTreeMap;

use gary_theme::{
    CAPTION_DOT_KEYS, CAPTION_PILL_KEY, NamedPalette, ThemePickerEvent, ThemePickerState, card_key,
    compute_layout, parse_hex_rgb, render_theme_picker,
};
use gary_ui::ThemeTokens;
use rune::render::cpu_boot::attach_text;
use rune::{El, ElementInfo, Env, Pixels, Runtime};
use tear_host::Failure;

use crate::ui_check::{
    color_dist as dist, dark_tokens, find_by_key as find_key, pixel_at, render_to_rgba,
    solid_pixels,
};

const VW: f32 = 1512.0;
const VH: f32 = 982.0;
const SCALE: f32 = 2.0;
const BLEED_PAD_PT: f32 = 2.0;
const PREVIEW_RGB: [u8; 3] = [40, 190, 175];
const BACKDROP_0_RGB: [u8; 3] = [25, 70, 210];
const BACKDROP_1_RGB: [u8; 3] = [30, 175, 95];

struct GpuThemeState {
    picker: ThemePickerState,
    catalog: Vec<NamedPalette>,
    tokens: ThemeTokens,
    previews: BTreeMap<String, Pixels>,
    backdrops: BTreeMap<String, Pixels>,
}

fn view(s: &GpuThemeState, _cx: &mut rune::Cx<GpuThemeState>) -> El {
    let layout = compute_layout(VW, VH);
    let backdrop = s
        .picker
        .selected_palette(&s.catalog)
        .and_then(|p| s.backdrops.get(&p.id).map(|px| (p.id.as_str(), px)));
    render_theme_picker(
        &s.picker,
        &s.catalog,
        &s.tokens,
        &layout,
        &s.previews,
        backdrop,
    )
}

fn px_at(buf: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
    pixel_at(buf, w, x as i32, y as i32).unwrap_or([0, 0, 0, 0])
}

fn allowed_card_rects(els: &[ElementInfo]) -> Vec<[f32; 4]> {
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

fn expected_scrimmed_dark(rgb: [u8; 3]) -> [u8; 3] {
    [
        (f32::from(rgb[0]) * 0.78).round() as u8,
        (f32::from(rgb[1]) * 0.78).round() as u8,
        (f32::from(rgb[2]) * 0.78).round() as u8,
    ]
}

fn assert_corners_match_backdrop(
    buf: &[u8],
    pw: usize,
    ph: usize,
    rgb: [u8; 3],
    phase: &str,
) -> Result<(), Failure> {
    let want = expected_scrimmed_dark(rgb);
    for (label, x, y) in [
        ("top-left", 24, 24),
        ("top-right", pw - 24, 24),
        ("bottom-left", 24, ph - 24),
        ("bottom-right", pw - 24, ph - 24),
    ] {
        let got = px_at(buf, pw, x, y);
        if got[3] < 245 || dist(got, want) > 36 {
            return Err(Failure::assert(
                "theme-gpu-backdrop-corner",
                format!(
                    "{phase} {label} ({x},{y}): expected scrimmed {want:?} opaque, got {got:?}"
                ),
            ));
        }
    }
    Ok(())
}

/// Scans every pixel outside cards and the caption pill at stride 1 to ensure the bright teal
/// card preview texture never bleeds onto the surrounding virtual backdrop.
fn assert_no_preview_bleed(
    buf: &[u8],
    pw: usize,
    ph: usize,
    els: &[ElementInfo],
    phase: &str,
) -> Result<(), Failure> {
    let rects = allowed_card_rects(els);
    let pad = BLEED_PAD_PT * SCALE;
    let mut rogue = 0usize;
    let mut first_rogue: Option<(usize, usize, [u8; 4])> = None;
    for y in 0..ph {
        let fy = y as f32;
        for x in 0..pw {
            let px = px_at(buf, pw, x, y);
            if px[3] < 16 || dist(px, PREVIEW_RGB) > 30 {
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
                "{phase}: found {rogue} rogue preview pixels on backdrop (first={first_rogue:?})"
            ),
        ));
    }
    Ok(())
}

pub(super) fn check_gpu_suite(catalog: &[NamedPalette]) -> Result<(), Failure> {
    let pw = (VW * SCALE) as u32;
    let ph = (VH * SCALE) as u32;

    let mut previews = BTreeMap::new();
    previews.insert(catalog[0].id.clone(), solid_pixels(64, 64, PREVIEW_RGB));
    let mut backdrops = BTreeMap::new();
    backdrops.insert(catalog[0].id.clone(), solid_pixels(64, 64, BACKDROP_0_RGB));
    backdrops.insert(catalog[1].id.clone(), solid_pixels(64, 64, BACKDROP_1_RGB));

    let mut rt = Runtime::new(
        GpuThemeState {
            picker: ThemePickerState::new(catalog[0].id.clone()),
            catalog: catalog.to_vec(),
            tokens: dark_tokens(),
            previews,
            backdrops,
        },
        view,
        (VW, VH),
        Env::new(true, SCALE),
    );
    rt.transparent = true;
    attach_text(&mut rt.text.atlas);

    // 1. Hidden canvas must remain completely transparent (alpha == 0).
    rt.settle_all();
    let _ = rt.frame(0.0);
    let hidden_buf = render_to_rgba(&mut rt, pw, ph)?;
    if hidden_buf.as_chunks::<4>().0.iter().any(|px| px[3] != 0) {
        return Err(Failure::assert(
            "theme-gpu-hidden-not-transparent",
            "hidden theme switcher painted non-zero alpha pixels",
        ));
    }

    // 2. Open mid-spring frame: card preview animates and zero preview bleed onto backdrop.
    let prev = std::mem::replace(&mut rt.state.picker, ThemePickerState::new(String::new()));
    (rt.state.picker, _) = prev.step(ThemePickerEvent::Open, catalog);
    rt.invalidate();
    let _ = rt.frame(1.0 / 60.0);
    let mid_buf = render_to_rgba(&mut rt, pw, ph)?;
    let mid_els = rt.elements();
    assert_no_preview_bleed(&mid_buf, pw as usize, ph as usize, &mid_els, "open-mid")?;

    // 3. Open & settle on Theme 0: assert backdrop corners, card preview, fallback neighbor, border, dots.
    rt.settle_all();
    let _ = rt.frame(0.0);
    let buf = render_to_rgba(&mut rt, pw, ph)?;
    let els = rt.elements();
    assert_corners_match_backdrop(&buf, pw as usize, ph as usize, BACKDROP_0_RGB, "theme-0")?;
    assert_no_preview_bleed(&buf, pw as usize, ph as usize, &els, "open-settled")?;

    let center_key = card_key(&catalog[0].id);
    let center = find_key(&els, &center_key)
        .ok_or_else(|| Failure::assert("theme-gpu-missing-center", "missing center card"))?;
    let cx = ((center.rect[0] + center.rect[2] * 0.5) * SCALE) as usize;
    let cy = ((center.rect[1] + center.rect[3] * 0.5) * SCALE) as usize;
    let center_px = px_at(&buf, pw as usize, cx, cy);
    if dist(center_px, PREVIEW_RGB) > 40 {
        return Err(Failure::assert(
            "theme-gpu-preview-pixels",
            format!("expected preview {PREVIEW_RGB:?} at ({cx},{cy}), got {center_px:?}"),
        ));
    }

    let neighbor_key = card_key(&catalog[1].id);
    let neighbor = find_key(&els, &neighbor_key).ok_or_else(|| {
        Failure::assert(
            "theme-gpu-missing-neighbor",
            "missing fallback neighbor card",
        )
    })?;
    let nx = ((neighbor.rect[0] + neighbor.rect[2] * 0.5) * SCALE) as usize;
    let ny = ((neighbor.rect[1] + neighbor.rect[3] * 0.5) * SCALE) as usize;
    if px_at(&buf, pw as usize, nx, ny)[3] < 200 {
        return Err(Failure::assert(
            "theme-gpu-fallback-empty",
            format!("expected opaque fallback stripe at ({nx},{ny})"),
        ));
    }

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

    // 4. Move to Theme 1: zero preview bleed mid-spring, corners switch to Theme 1 backdrop on settle.
    let prev = std::mem::replace(&mut rt.state.picker, ThemePickerState::new(String::new()));
    (rt.state.picker, _) = prev.step(ThemePickerEvent::Move(1), catalog);
    rt.invalidate();
    let _ = rt.frame(1.0 / 60.0);
    let move_buf = render_to_rgba(&mut rt, pw, ph)?;
    let move_els = rt.elements();
    assert_no_preview_bleed(&move_buf, pw as usize, ph as usize, &move_els, "move-mid")?;

    rt.settle_all();
    let _ = rt.frame(0.0);
    let theme1_buf = render_to_rgba(&mut rt, pw, ph)?;
    assert_corners_match_backdrop(
        &theme1_buf,
        pw as usize,
        ph as usize,
        BACKDROP_1_RGB,
        "theme-1",
    )?;
    Ok(())
}
