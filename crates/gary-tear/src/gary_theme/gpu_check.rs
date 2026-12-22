//! Offscreen Metal GPU pixel checks for `gary-theme`:
//! - Hidden canvas `alpha == 0`
//! - Pre-warmed zero-stripe Frame 0 on `Open`
//! - True Metal fade-in (`0.05 < f1 < 0.85`, `f6 > f1`, `settled >= 0.95`) + premul check
//! - True Metal fade-out on `Dismiss` and `Commit` (`settled > mid > end`, `Hide` on `CloseFinished`)
//! - Mid-close reopen cancel ignoring stale `CloseFinished`
//! - Virtual wallpaper backdrop, cross-theme switch, border, dots, zero card-preview bleed.

use std::collections::BTreeMap;

use gary_theme::{
    CAPTION_DOT_KEYS, CAPTION_PILL_KEY, NamedPalette, ThemeMode, ThemePickerEffect,
    ThemePickerEvent, ThemePickerState, apply_token_effect, card_key, compute_layout,
    parse_hex_rgb, prewarm_plan, render_theme_picker,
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
const OTHER_PREVIEW_RGB: [u8; 3] = [185, 85, 220];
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

fn center_px_of(buf: &[u8], pw: usize, els: &[ElementInfo], key: &str) -> Result<[u8; 4], Failure> {
    let el = find_key(els, key)
        .ok_or_else(|| Failure::assert("theme-gpu-missing-el", format!("missing {key}")))?;
    let cx = ((el.rect[0] + el.rect[2] * 0.5) * SCALE) as usize;
    let cy = ((el.rect[1] + el.rect[3] * 0.5) * SCALE) as usize;
    Ok(px_at(buf, pw, cx, cy))
}

fn assert_all_transparent(buf: &[u8], phase: &str) -> Result<(), Failure> {
    if let Some(bad) = buf.as_chunks::<4>().0.iter().find(|px| px[3] != 0) {
        return Err(Failure::assert(
            "theme-gpu-hidden-not-transparent",
            format!("{phase}: expected alpha==0 across canvas, found {bad:?}"),
        ));
    }
    Ok(())
}

fn assert_zero_fallbacks(els: &[ElementInfo], phase: &str) -> Result<(), Failure> {
    let count = els
        .iter()
        .filter(|e| {
            !e.exiting
                && e.key
                    .as_deref()
                    .is_some_and(|k| k.starts_with("theme.card.fallback."))
        })
        .count();
    if count != 0 {
        return Err(Failure::assert(
            "theme-gpu-fallback-flash",
            format!("{phase}: expected 0 fallback stripe containers, got {count}"),
        ));
    }
    Ok(())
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

fn step_picker(
    rt: &mut Runtime<GpuThemeState>,
    ev: ThemePickerEvent,
    catalog: &[NamedPalette],
) -> Vec<ThemePickerEffect> {
    let prev = std::mem::replace(&mut rt.state.picker, ThemePickerState::new(String::new()));
    let (next, fx) = prev.step(ev, catalog);
    rt.state.picker = next;
    rt.invalidate();
    fx
}

fn advance_frames(rt: &mut Runtime<GpuThemeState>, count: usize) {
    for _ in 0..count {
        let _ = rt.frame(1.0 / 60.0);
    }
}

fn check_premul_rgb(px: [u8; 4], rgb: [u8; 3], phase: &str) -> Result<(), Failure> {
    let alpha = f32::from(px[3]) / 255.0;
    let err = [0usize, 1, 2]
        .into_iter()
        .map(|c| (f32::from(px[c]) - f32::from(rgb[c]) * alpha).abs())
        .fold(0.0_f32, f32::max);
    if err > 4.0 {
        return Err(Failure::assert(
            "theme-gpu-premul",
            format!("{phase}: center px {px:?} premul err {err:.2} > 4.0 vs {rgb:?} * {alpha:.3}"),
        ));
    }
    Ok(())
}

fn extract_close_token(fx: &[ThemePickerEffect], phase: &str) -> Result<u64, Failure> {
    if fx.contains(&ThemePickerEffect::Hide) {
        return Err(Failure::assert(
            "theme-gpu-premature-hide",
            format!("{phase}: must NOT emit Hide before CloseFinished, got {fx:?}"),
        ));
    }
    if !fx.contains(&ThemePickerEffect::ReleaseInput) {
        return Err(Failure::assert(
            "theme-gpu-missing-release-input",
            format!("{phase}: must emit ReleaseInput immediately, got {fx:?}"),
        ));
    }
    fx.iter()
        .find_map(|e| match e {
            ThemePickerEffect::BeginFadeOut { token } => Some(*token),
            _ => None,
        })
        .ok_or_else(|| {
            Failure::assert(
                "theme-gpu-missing-begin-fade-out",
                format!("{phase}: expected BeginFadeOut, got {fx:?}"),
            )
        })
}

fn unpremul_rgb(px: [u8; 4]) -> [u8; 3] {
    if px[3] == 0 {
        return [0, 0, 0];
    }
    let a = f32::from(px[3]) / 255.0;
    [
        (f32::from(px[0]) / a).round().clamp(0.0, 255.0) as u8,
        (f32::from(px[1]) / a).round().clamp(0.0, 255.0) as u8,
        (f32::from(px[2]) / a).round().clamp(0.0, 255.0) as u8,
    ]
}

fn check_dismiss_freezes_tokens_during_fade(
    catalog: &[NamedPalette],
    pw: u32,
    ph: u32,
) -> Result<(), Failure> {
    let dark_idx = catalog
        .iter()
        .position(|p| p.mode == ThemeMode::Dark)
        .ok_or_else(|| Failure::assert("theme-gpu-no-dark", "catalog missing dark theme"))?;
    let light_idx = catalog
        .iter()
        .position(|p| p.mode == ThemeMode::Light)
        .ok_or_else(|| Failure::assert("theme-gpu-no-light", "catalog missing light theme"))?;
    let committed_theme = catalog[dark_idx].to_theme();
    let mut backdrops = BTreeMap::new();
    backdrops.insert(
        catalog[light_idx].id.clone(),
        solid_pixels(64, 64, [200, 210, 230]),
    );
    let mut rt = Runtime::new(
        GpuThemeState {
            picker: ThemePickerState::new(catalog[dark_idx].id.clone()),
            catalog: catalog.to_vec(),
            tokens: ThemeTokens::from_theme(&committed_theme),
            previews: BTreeMap::new(),
            backdrops,
        },
        view,
        (VW, VH),
        Env::new(true, SCALE),
    );
    rt.transparent = true;
    attach_text(&mut rt.text.atlas);

    let open_fx = step_picker(&mut rt, ThemePickerEvent::Open, catalog);
    for fx in &open_fx {
        apply_token_effect(&mut rt.state.tokens, &committed_theme, &rt.state.picker, fx);
    }
    let preview_fx = step_picker(&mut rt, ThemePickerEvent::SelectIndex(light_idx), catalog);
    for fx in &preview_fx {
        apply_token_effect(&mut rt.state.tokens, &committed_theme, &rt.state.picker, fx);
    }
    if rt.state.tokens.is_dark {
        return Err(Failure::assert(
            "theme-gpu-preview-not-light",
            "expected light tokens while previewing light theme",
        ));
    }
    rt.settle_all();
    let _ = rt.frame(0.0);

    // Dismiss emits RevertPreview + BeginFadeOut; tokens MUST stay light during Closing fade-out.
    let dismiss_fx = step_picker(&mut rt, ThemePickerEvent::Dismiss, catalog);
    let close_token = extract_close_token(&dismiss_fx, "light-preview-dismiss")?;
    if !dismiss_fx.contains(&ThemePickerEffect::RevertPreview) {
        return Err(Failure::assert(
            "theme-gpu-dismiss-missing-revert",
            format!("expected RevertPreview on Dismiss after preview, got {dismiss_fx:?}"),
        ));
    }
    for fx in &dismiss_fx {
        apply_token_effect(&mut rt.state.tokens, &committed_theme, &rt.state.picker, fx);
    }
    if rt.state.tokens.is_dark {
        return Err(Failure::assert(
            "theme-gpu-closing-flipped-tokens",
            "overlay tokens flipped back to dark during Closing fade-out",
        ));
    }

    advance_frames(&mut rt, 3);
    let mid_buf = render_to_rgba(&mut rt, pw, ph)?;
    let mid_els = rt.elements();
    let corner_px = px_at(&mid_buf, pw as usize, 24, 24);
    let corner_rgb = unpremul_rgb(corner_px);
    let light_scrim = [176, 185, 202];
    let dark_scrim = [156, 164, 179];
    let err_light = dist(
        [corner_rgb[0], corner_rgb[1], corner_rgb[2], 255],
        light_scrim,
    );
    let err_dark = dist(
        [corner_rgb[0], corner_rgb[1], corner_rgb[2], 255],
        dark_scrim,
    );
    if err_light >= err_dark {
        return Err(Failure::assert(
            "theme-gpu-closing-scrim-flipped",
            format!(
                "mid-close scrim {corner_rgb:?} closer to dark {dark_scrim:?} than light {light_scrim:?}"
            ),
        ));
    }
    let pill = find_key(&mid_els, CAPTION_PILL_KEY)
        .ok_or_else(|| Failure::assert("theme-gpu-closing-pill-missing", "missing caption pill"))?;
    let pill_x = ((pill.rect[0] + 10.0) * SCALE) as usize;
    let pill_y = ((pill.rect[1] + pill.rect[3] * 0.5) * SCALE) as usize;
    let pill_rgb = unpremul_rgb(px_at(&mid_buf, pw as usize, pill_x, pill_y));
    let pill_luma =
        (f32::from(pill_rgb[0]) + f32::from(pill_rgb[1]) + f32::from(pill_rgb[2])) / 3.0;
    if pill_luma < 180.0 {
        return Err(Failure::assert(
            "theme-gpu-closing-pill-flipped",
            format!("mid-close caption pill {pill_rgb:?} (luma {pill_luma:.1}) flipped to dark"),
        ));
    }

    // Matching CloseFinished emits Hide and restores committed dark tokens.
    let fin_fx = step_picker(
        &mut rt,
        ThemePickerEvent::CloseFinished { token: close_token },
        catalog,
    );
    for fx in &fin_fx {
        apply_token_effect(&mut rt.state.tokens, &committed_theme, &rt.state.picker, fx);
    }
    if !rt.state.tokens.is_dark {
        return Err(Failure::assert(
            "theme-gpu-hide-did-not-restore-tokens",
            "expected Hide to restore committed dark tokens",
        ));
    }
    rt.settle_all();
    let _ = rt.frame(0.0);
    assert_all_transparent(&render_to_rgba(&mut rt, pw, ph)?, "after-light-dismiss")
}

pub(super) fn check_gpu_suite(catalog: &[NamedPalette]) -> Result<(), Failure> {
    let pw = (VW * SCALE) as u32;
    let ph = (VH * SCALE) as u32;
    let layout = compute_layout(VW, VH);

    // Pre-warm ALL visible card previews BEFORE Open.
    let (warm_previews, _) = prewarm_plan(catalog, &catalog[0].id, layout.radius);
    let mut previews = BTreeMap::new();
    for id in warm_previews {
        let rgb = if id == catalog[0].id {
            PREVIEW_RGB
        } else {
            OTHER_PREVIEW_RGB
        };
        previews.insert(id, solid_pixels(64, 64, rgb));
    }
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
    assert_all_transparent(&hidden_buf, "hidden-initial")?;

    // 2. True Metal fade-in proof: Hidden -> Open via 1/60s frames + zero fallback flash.
    let center_key = card_key(&catalog[0].id);
    let _ = step_picker(&mut rt, ThemePickerEvent::Open, catalog);
    let _ = rt.frame(1.0 / 60.0);
    let f1_buf = render_to_rgba(&mut rt, pw, ph)?;
    let f1_els = rt.elements();
    assert_zero_fallbacks(&f1_els, "open-frame-1")?;
    assert_no_preview_bleed(&f1_buf, pw as usize, ph as usize, &f1_els, "open-mid")?;
    let f1_px = center_px_of(&f1_buf, pw as usize, &f1_els, &center_key)?;
    let f1_corner = px_at(&f1_buf, pw as usize, 24, 24);
    let f1_ratio = f32::from(f1_px[3]) / 255.0;
    if !(0.05 < f1_ratio && f1_ratio < 0.85) {
        return Err(Failure::assert(
            "theme-gpu-fade-in-f1",
            format!("expected 0.05 < f1_ratio < 0.85, got {f1_ratio:.3} (px={f1_px:?})"),
        ));
    }
    if (i32::from(f1_px[3]) - i32::from(f1_corner[3])).abs() > 2 {
        return Err(Failure::assert(
            "theme-gpu-non-isolated-fade",
            format!(
                "expected single isolated layer fade (center alpha {} ~= corner alpha {})",
                f1_px[3], f1_corner[3]
            ),
        ));
    }
    check_premul_rgb(f1_px, PREVIEW_RGB, "open-mid")?;

    advance_frames(&mut rt, 5);
    let f6_buf = render_to_rgba(&mut rt, pw, ph)?;
    let f6_px = center_px_of(&f6_buf, pw as usize, &rt.elements(), &center_key)?;
    let f6_ratio = f32::from(f6_px[3]) / 255.0;
    if f6_px[3] <= f1_px[3] {
        return Err(Failure::assert(
            "theme-gpu-fade-in-non-monotonic",
            format!("expected f6 ({f6_ratio:.3}) > f1 ({f1_ratio:.3})"),
        ));
    }

    // 3. Settled Open on Theme 0: assert opacity ~1.0, backdrop corners, preview, neighbor, border, dots.
    rt.settle_all();
    let _ = rt.frame(0.0);
    let buf = render_to_rgba(&mut rt, pw, ph)?;
    let els = rt.elements();
    let settled_px = center_px_of(&buf, pw as usize, &els, &center_key)?;
    let settled_ratio = f32::from(settled_px[3]) / 255.0;
    if settled_ratio < 0.95 {
        return Err(Failure::assert(
            "theme-gpu-fade-in-settled",
            format!("expected settled ratio >= 0.95, got {settled_ratio:.3}"),
        ));
    }
    assert_corners_match_backdrop(&buf, pw as usize, ph as usize, BACKDROP_0_RGB, "theme-0")?;
    assert_no_preview_bleed(&buf, pw as usize, ph as usize, &els, "open-settled")?;
    if dist(settled_px, PREVIEW_RGB) > 40 {
        return Err(Failure::assert(
            "theme-gpu-preview-pixels",
            format!("expected preview {PREVIEW_RGB:?}, got {settled_px:?}"),
        ));
    }

    let neighbor_key = card_key(&catalog[1].id);
    let neighbor_px = center_px_of(&buf, pw as usize, &els, &neighbor_key)?;
    if neighbor_px[3] < 200 {
        return Err(Failure::assert(
            "theme-gpu-neighbor-empty",
            format!("expected opaque pre-warmed neighbor card, got {neighbor_px:?}"),
        ));
    }

    let center = find_key(&els, &center_key)
        .ok_or_else(|| Failure::assert("theme-gpu-missing-center", "missing center card"))?;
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

    // 4. True Metal fade-out proof on Dismiss: settled > mid_close > end_close, then CloseFinished -> alpha == 0.
    let dismiss_fx = step_picker(&mut rt, ThemePickerEvent::Dismiss, catalog);
    let dismiss_token = extract_close_token(&dismiss_fx, "dismiss")?;
    advance_frames(&mut rt, 3);
    let mid_close_buf = render_to_rgba(&mut rt, pw, ph)?;
    let mid_close_px = center_px_of(&mid_close_buf, pw as usize, &rt.elements(), &center_key)?;
    advance_frames(&mut rt, 15);
    let end_close_buf = render_to_rgba(&mut rt, pw, ph)?;
    let end_close_px = center_px_of(&end_close_buf, pw as usize, &rt.elements(), &center_key)?;
    let mid_close_ratio = f32::from(mid_close_px[3]) / 255.0;
    let end_close_ratio = f32::from(end_close_px[3]) / 255.0;
    if !(settled_px[3] > mid_close_px[3] && mid_close_px[3] > end_close_px[3]) {
        return Err(Failure::assert(
            "theme-gpu-fade-out-non-monotonic",
            format!(
                "expected settled ({settled_ratio:.3}) > mid ({mid_close_ratio:.3}) > end ({end_close_ratio:.3})"
            ),
        ));
    }
    let fin_fx = step_picker(
        &mut rt,
        ThemePickerEvent::CloseFinished {
            token: dismiss_token,
        },
        catalog,
    );
    if !fin_fx.contains(&ThemePickerEffect::Hide) || rt.state.picker.is_visible() {
        return Err(Failure::assert(
            "theme-gpu-close-finished-did-not-hide",
            format!("expected Hide on matching CloseFinished, got {fin_fx:?}"),
        ));
    }
    rt.settle_all();
    let _ = rt.frame(0.0);
    assert_all_transparent(&render_to_rgba(&mut rt, pw, ph)?, "after-dismiss")?;

    // 5. Mid-close reopen cancel proof: Dismiss -> 3 frames -> Open -> stale CloseFinished ignored -> alpha >= 245.
    let _ = step_picker(&mut rt, ThemePickerEvent::Open, catalog);
    rt.settle_all();
    let _ = rt.frame(0.0);
    let cancel_fx = step_picker(&mut rt, ThemePickerEvent::Dismiss, catalog);
    let stale_token = extract_close_token(&cancel_fx, "reopen-cancel")?;
    advance_frames(&mut rt, 3);
    let reopen_fx = step_picker(&mut rt, ThemePickerEvent::Open, catalog);
    if !reopen_fx.contains(&ThemePickerEffect::Show) || reopen_fx.contains(&ThemePickerEffect::Hide)
    {
        return Err(Failure::assert(
            "theme-gpu-reopen-effects",
            format!("expected Show without Hide on reopen during Closing, got {reopen_fx:?}"),
        ));
    }
    let stale_fx = step_picker(
        &mut rt,
        ThemePickerEvent::CloseFinished { token: stale_token },
        catalog,
    );
    if !stale_fx.is_empty() || !rt.state.picker.is_open() {
        return Err(Failure::assert(
            "theme-gpu-stale-close-not-ignored",
            format!("stale CloseFinished must be ignored while Open, got {stale_fx:?}"),
        ));
    }
    rt.settle_all();
    let _ = rt.frame(0.0);
    let reopened_buf = render_to_rgba(&mut rt, pw, ph)?;
    let reopened_px = center_px_of(&reopened_buf, pw as usize, &rt.elements(), &center_key)?;
    if reopened_px[3] < 245 {
        return Err(Failure::assert(
            "theme-gpu-reopen-opacity",
            format!("expected reopened alpha >= 245, got {reopened_px:?}"),
        ));
    }

    // 6. Move to Theme 1: zero preview bleed mid-spring, corners switch to Theme 1 backdrop on settle.
    let _ = step_picker(&mut rt, ThemePickerEvent::Move(1), catalog);
    let _ = rt.frame(1.0 / 60.0);
    let move_buf = render_to_rgba(&mut rt, pw, ph)?;
    assert_no_preview_bleed(
        &move_buf,
        pw as usize,
        ph as usize,
        &rt.elements(),
        "move-mid",
    )?;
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

    // 7. Separate Commit fade-out proof: Commit emits ReleaseInput + BeginFadeOut + CommitTheme + SyncTargets (NO Hide).
    let commit_fx = step_picker(&mut rt, ThemePickerEvent::Commit, catalog);
    let commit_token = extract_close_token(&commit_fx, "commit")?;
    let has_commit = commit_fx
        .iter()
        .any(|e| matches!(e, ThemePickerEffect::CommitTheme(_)));
    let has_sync = commit_fx
        .iter()
        .any(|e| matches!(e, ThemePickerEffect::SyncTargets(_)));
    if !has_commit || !has_sync {
        return Err(Failure::assert(
            "theme-gpu-commit-effects",
            format!("expected CommitTheme + SyncTargets, got {commit_fx:?}"),
        ));
    }
    advance_frames(&mut rt, 3);
    let commit_mid_buf = render_to_rgba(&mut rt, pw, ph)?;
    let theme1_key = card_key(&catalog[1].id);
    let commit_mid_px = center_px_of(&commit_mid_buf, pw as usize, &rt.elements(), &theme1_key)?;
    if commit_mid_px[3] >= 245 {
        return Err(Failure::assert(
            "theme-gpu-commit-no-fade",
            format!("expected Commit fade-out alpha < 245 after 3 frames, got {commit_mid_px:?}"),
        ));
    }
    let commit_fin_fx = step_picker(
        &mut rt,
        ThemePickerEvent::CloseFinished {
            token: commit_token,
        },
        catalog,
    );
    if !commit_fin_fx.contains(&ThemePickerEffect::Hide) || rt.state.picker.is_visible() {
        return Err(Failure::assert(
            "theme-gpu-commit-hide-failed",
            format!("expected Hide after Commit CloseFinished, got {commit_fin_fx:?}"),
        ));
    }
    rt.settle_all();
    let _ = rt.frame(0.0);
    assert_all_transparent(&render_to_rgba(&mut rt, pw, ph)?, "after-commit")?;

    check_dismiss_freezes_tokens_during_fade(catalog, pw, ph)?;
    Ok(())
}
