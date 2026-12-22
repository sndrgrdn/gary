//! CPU layout, draw-order, caption-pill, pre-warm zero-stripe, Closing, and spring checks.

use std::collections::BTreeMap;

use gary_theme::{
    CAPTION_DOT_KEYS, CAPTION_HEIGHT, CAPTION_PILL_KEY, EXPANDED_HEIGHT, EXPANSION_WIDTH,
    NamedPalette, SLICE_WIDTH, ThemePickerEffect, ThemePickerEvent, ThemePickerState, card_key,
    compute_layout, prewarm_plan, render_theme_picker,
};
use gary_ui::ThemeTokens;
use rune::render::cpu_boot::attach_text;
use rune::{El, Env, Pixels, Runtime};
use tear_host::Failure;

use crate::ui_check::{dark_tokens, find_by_key as find_key, light_tokens, solid_pixels};

const VIEWPORT: (f32, f32) = (1512.0, 982.0);
const SIZE_EPS: f32 = 1.0;

struct ViewState {
    picker: ThemePickerState,
    catalog: Vec<NamedPalette>,
    tokens: ThemeTokens,
    previews: BTreeMap<String, Pixels>,
    backdrop: Option<(String, Pixels)>,
}

fn view(s: &ViewState, _cx: &mut rune::Cx<ViewState>) -> El {
    let layout = compute_layout(VIEWPORT.0, VIEWPORT.1);
    let bd = s.backdrop.as_ref().map(|(id, px)| (id.as_str(), px));
    render_theme_picker(&s.picker, &s.catalog, &s.tokens, &layout, &s.previews, bd)
}

fn build_warm_previews(catalog: &[NamedPalette], active_id: &str) -> BTreeMap<String, Pixels> {
    let layout = compute_layout(VIEWPORT.0, VIEWPORT.1);
    let (preview_ids, _) = prewarm_plan(catalog, active_id, layout.radius);
    let mut map = BTreeMap::new();
    for id in preview_ids {
        map.insert(id, solid_pixels(16, 16, [48, 130, 185]));
    }
    map
}

fn check_theme_layout(
    name: &str,
    tokens: ThemeTokens,
    catalog: &[NamedPalette],
) -> Result<(), Failure> {
    let selected_id = catalog[0].id.clone();
    let previews = build_warm_previews(catalog, &selected_id);
    let mut rt = Runtime::new(
        ViewState {
            picker: ThemePickerState::new(selected_id.clone()),
            catalog: catalog.to_vec(),
            tokens,
            previews,
            backdrop: Some((selected_id.clone(), solid_pixels(32, 32, [28, 72, 180]))),
        },
        view,
        VIEWPORT,
        Env::new(true, 2.0),
    );
    rt.transparent = true;
    attach_text(&mut rt.text.atlas);

    // Hidden state keeps theme.root mounted for spring interpolation 0.0 -> 1.0.
    rt.settle_all();
    let _ = rt.frame(0.0);
    let hidden_els = rt.elements();
    let root = find_key(&hidden_els, "theme.root").ok_or_else(|| {
        Failure::assert(
            "theme-hidden-root-missing",
            format!("{name}: theme.root must stay mounted while Hidden"),
        )
    })?;
    if (root.rect[2] - VIEWPORT.0).abs() > SIZE_EPS || (root.rect[3] - VIEWPORT.1).abs() > SIZE_EPS
    {
        return Err(Failure::assert(
            "theme-hidden-root-size",
            format!("{name}: expected {VIEWPORT:?}, got {:?}", root.rect),
        ));
    }

    // Frame 0 of Open with pre-warmed previews must emit ZERO fallback stripe containers.
    let prev = std::mem::replace(&mut rt.state.picker, ThemePickerState::new(String::new()));
    (rt.state.picker, _) = prev.step(ThemePickerEvent::Open, catalog);
    rt.invalidate();
    let _ = rt.frame(1.0 / 60.0);
    let frame0_els = rt.elements();
    let fallback_count = frame0_els
        .iter()
        .filter(|e| {
            !e.exiting
                && e.layer_opacity > 0.0
                && e.key
                    .as_deref()
                    .is_some_and(|k| k.starts_with("theme.card.fallback."))
        })
        .count();
    if fallback_count != 0 {
        return Err(Failure::assert(
            "theme-frame0-fallback-flash",
            format!(
                "{name}: expected 0 fallback stripe containers on Frame 0, got {fallback_count}"
            ),
        ));
    }

    rt.settle_all();
    let _ = rt.frame(0.0);
    let els = rt.elements();

    // 0. Virtual backdrop layers cover the full display and precede all cards & caption pill.
    let backdrop_key = format!("theme.backdrop.{selected_id}");
    let mut max_bg_idx = 0usize;
    for bg_key in [
        "theme.backdrop.base",
        backdrop_key.as_str(),
        "theme.backdrop.scrim",
    ] {
        let Some(pos) = els
            .iter()
            .position(|e| !e.exiting && e.key.as_deref() == Some(bg_key))
        else {
            return Err(Failure::assert(
                "theme-backdrop-missing",
                format!("{name}: missing {bg_key}"),
            ));
        };
        let r = els[pos].rect;
        if r[0].abs() > SIZE_EPS
            || r[1].abs() > SIZE_EPS
            || (r[2] - VIEWPORT.0).abs() > SIZE_EPS
            || (r[3] - VIEWPORT.1).abs() > SIZE_EPS
        {
            return Err(Failure::assert(
                "theme-backdrop-bounds",
                format!("{name}: {bg_key} expected full viewport {VIEWPORT:?}, got {r:?}"),
            ));
        }
        max_bg_idx = max_bg_idx.max(pos);
    }
    let min_fg_idx = els
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            !e.exiting
                && e.key
                    .as_deref()
                    .is_some_and(|k| k.starts_with("theme.card.") || k == CAPTION_PILL_KEY)
        })
        .map(|(i, _)| i)
        .min()
        .ok_or_else(|| Failure::assert("theme-fg-missing", format!("{name}: missing deck/pill")))?;
    if max_bg_idx >= min_fg_idx {
        return Err(Failure::assert(
            "theme-backdrop-order",
            format!(
                "{name}: backdrop index {max_bg_idx} must precede deck/pill index {min_fg_idx}"
            ),
        ));
    }

    // 1. Center card settled at exact 768x475.
    let center_key = card_key(&selected_id);
    let center = find_key(&els, &center_key).ok_or_else(|| {
        Failure::assert(
            "theme-center-card-missing",
            format!("{name}: missing {center_key}"),
        )
    })?;
    if (center.rect[2] - EXPANSION_WIDTH).abs() > SIZE_EPS
        || (center.rect[3] - EXPANDED_HEIGHT).abs() > SIZE_EPS
    {
        return Err(Failure::assert(
            "theme-center-card-size",
            format!(
                "{name}: expected {EXPANSION_WIDTH}x{EXPANDED_HEIGHT}, got {:?}",
                center.rect
            ),
        ));
    }

    // 2. Selected card MUST be drawn last (highest element index among cards).
    let last_card_key = els
        .iter()
        .rev()
        .filter(|e| !e.exiting)
        .find_map(|e| e.key.as_deref().filter(|k| k.starts_with("theme.card.")))
        .unwrap_or("");
    if last_card_key != center_key {
        return Err(Failure::assert(
            "theme-draw-order",
            format!("{name}: expected selected card {center_key} last, got {last_card_key}"),
        ));
    }

    // 3. Caption pill 40pt tall, zero text_cut, 6 non-overlapping 9x9 swatch dots.
    let pill = find_key(&els, CAPTION_PILL_KEY).ok_or_else(|| {
        Failure::assert(
            "theme-caption-pill-missing",
            format!("{name}: missing pill"),
        )
    })?;
    if (pill.rect[3] - CAPTION_HEIGHT).abs() > SIZE_EPS {
        return Err(Failure::assert(
            "theme-caption-height",
            format!(
                "{name}: expected {CAPTION_HEIGHT}pt pill, got {:?}",
                pill.rect
            ),
        ));
    }
    let mut dot_rects = Vec::new();
    for dk in CAPTION_DOT_KEYS {
        let dot = find_key(&els, dk).ok_or_else(|| {
            Failure::assert("theme-caption-dot-missing", format!("{name}: missing {dk}"))
        })?;
        if (dot.rect[2] - 9.0).abs() > SIZE_EPS || (dot.rect[3] - 9.0).abs() > SIZE_EPS {
            return Err(Failure::assert(
                "theme-caption-dot-size",
                format!("{name}: {dk} expected 9x9, got {:?}", dot.rect),
            ));
        }
        dot_rects.push(dot.rect);
    }
    for pair in dot_rects.windows(2) {
        if pair[0][0] + pair[0][2] > pair[1][0] + 0.25 {
            return Err(Failure::assert(
                "theme-caption-dots-overlap",
                format!("{name}: dots overlap: {:?} vs {:?}", pair[0], pair[1]),
            ));
        }
    }
    for el in &els {
        if !el.exiting && el.text_cut {
            return Err(Failure::assert(
                "theme-text-cut",
                format!("{name}: truncated text {:?} at {:?}", el.text, el.rect),
            ));
        }
    }

    // 4. Filter query pill & "No matches" empty state.
    let prev = std::mem::replace(&mut rt.state.picker, ThemePickerState::new(String::new()));
    (rt.state.picker, _) = prev.step(ThemePickerEvent::SetQuery("zzzz-none".to_owned()), catalog);
    rt.invalidate();
    rt.settle_all();
    let _ = rt.frame(0.0);
    let empty_els = rt.elements();
    let has_empty = empty_els
        .iter()
        .any(|e| !e.exiting && e.text.as_deref() == Some("No matches"));
    if !has_empty {
        return Err(Failure::assert(
            "theme-empty-label-missing",
            format!("{name}: expected \"No matches\" in caption pill"),
        ));
    }
    let has_query = empty_els
        .iter()
        .any(|e| !e.exiting && e.text.as_deref() == Some("zzzz-none"));
    if !has_query {
        return Err(Failure::assert(
            "theme-query-label-missing",
            format!("{name}: expected filter query in caption pill"),
        ));
    }

    // 5. Closing keeps backdrop, cards, and caption pill rendered while fading out.
    let prev = std::mem::replace(&mut rt.state.picker, ThemePickerState::new(String::new()));
    (rt.state.picker, _) = prev.step(ThemePickerEvent::SetQuery(String::new()), catalog);
    let prev = std::mem::replace(&mut rt.state.picker, ThemePickerState::new(String::new()));
    let (closing, close_fx) = prev.step(ThemePickerEvent::Dismiss, catalog);
    rt.state.picker = closing;
    if !matches!(rt.state.picker, ThemePickerState::Closing { .. })
        || close_fx.contains(&ThemePickerEffect::Hide)
    {
        return Err(Failure::assert(
            "theme-dismiss-did-not-close",
            format!("{name}: Dismiss must enter Closing without Hide, got {close_fx:?}"),
        ));
    }
    rt.invalidate();
    let _ = rt.frame(1.0 / 60.0);
    let closing_els = rt.elements();
    for required in [
        "theme.backdrop.base",
        backdrop_key.as_str(),
        "theme.backdrop.scrim",
        center_key.as_str(),
        CAPTION_PILL_KEY,
    ] {
        if find_key(&closing_els, required).is_none() {
            return Err(Failure::assert(
                "theme-closing-missing-element",
                format!("{name}: Closing dropped {required} during fade-out"),
            ));
        }
    }

    Ok(())
}

fn check_mid_spring_progression(catalog: &[NamedPalette]) -> Result<(), Failure> {
    let mut picker = ThemePickerState::new(catalog[0].id.clone());
    (picker, _) = picker.step(ThemePickerEvent::Open, catalog);
    let next_id = catalog[1].id.clone();
    let mut rt = Runtime::new(
        ViewState {
            picker,
            catalog: catalog.to_vec(),
            tokens: dark_tokens(),
            previews: BTreeMap::new(),
            backdrop: None,
        },
        view,
        VIEWPORT,
        Env::new(true, 2.0),
    );
    rt.transparent = true;
    attach_text(&mut rt.text.atlas);
    rt.settle_all();
    let _ = rt.frame(0.0);

    let prev = std::mem::replace(&mut rt.state.picker, ThemePickerState::new(String::new()));
    (rt.state.picker, _) = prev.step(ThemePickerEvent::Move(1), catalog);
    rt.invalidate();
    let _ = rt.frame(1.0 / 60.0);
    let mut saw_intermediate = false;
    let next_key = card_key(&next_id);
    for _ in 0..8 {
        let _ = rt.frame(1.0 / 60.0);
        if let Some(el) = find_key(&rt.elements(), &next_key)
            && el.rect[2] > SLICE_WIDTH + 4.0
            && el.rect[2] < EXPANSION_WIDTH - 4.0
        {
            saw_intermediate = true;
            break;
        }
    }
    if !saw_intermediate {
        let last = find_key(&rt.elements(), &next_key).map(|e| (e.rect, e.target));
        return Err(Failure::assert(
            "theme-spring-no-intermediate-frame",
            format!("expected intermediate animated width for {next_key}, got {last:?}"),
        ));
    }
    rt.settle_all();
    let _ = rt.frame(0.0);
    let settled_els = rt.elements();
    let settled = find_key(&settled_els, &next_key).ok_or_else(|| {
        Failure::assert(
            "theme-spring-settled-missing",
            "next card vanished after settle",
        )
    })?;
    if (settled.rect[2] - EXPANSION_WIDTH).abs() > SIZE_EPS
        || (settled.rect[3] - EXPANDED_HEIGHT).abs() > SIZE_EPS
    {
        return Err(Failure::assert(
            "theme-spring-settled-size",
            format!(
                "expected settled {EXPANSION_WIDTH}x{EXPANDED_HEIGHT}, got {:?}",
                settled.rect
            ),
        ));
    }
    Ok(())
}

pub(super) fn check_render_suite(catalog: &[NamedPalette]) -> Result<(), Failure> {
    check_theme_layout("dark", dark_tokens(), catalog)?;
    let light = light_tokens()?;
    check_theme_layout("light", light, catalog)?;
    check_mid_spring_progression(catalog)?;
    Ok(())
}
