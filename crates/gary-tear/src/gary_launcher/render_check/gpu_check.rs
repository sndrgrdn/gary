//! Headless Metal GPU offscreen pixel verification for `gary_launcher`.

#[path = "gpu_shadow.rs"]
mod gpu_shadow;

use std::collections::BTreeMap;

use gary_launcher::{
    FrecencyStore, FxRates, LAUNCHER_SHADOW_PAD, LAUNCHER_WIDTH, LauncherEvent, LauncherMachine,
    LauncherPhase, LauncherRow, render_launcher_padded,
};
use gary_ui::ThemeTokens;
use rune::render::cpu_boot::attach_text;
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{El, ElementInfo, Env, Pixels, Runtime, TxHandler, col, el};
use tear_host::Failure;

use super::super::actions::{AppsPreset, apps_for_preset};
use super::super::{BASE_NOW_UNIX, SAMPLE_FX_JSON};
use super::{ICON_SLOT_SIZE, MAX_CARD_HEIGHT, SCALE, assert_true, find_by_key, sample_app_icons};

const CANVAS_W: f32 = LAUNCHER_WIDTH + LAUNCHER_SHADOW_PAD * 2.0;
const CANVAS_H: f32 = MAX_CARD_HEIGHT + LAUNCHER_SHADOW_PAD * 2.0;
const LONG_QUERY_89: &str =
    "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_tail_end_marker!";

pub(super) struct GpuState {
    pub(super) phase: LauncherPhase,
    pub(super) pending_phase: Option<LauncherPhase>,
    pub(super) tokens: ThemeTokens,
    pub(super) icons: BTreeMap<String, Pixels>,
}

fn render_padded_view(state: &GpuState, _cx: &mut rune::Cx<GpuState>) -> El {
    let driver = el()
        .key("gpu.driver")
        .size(1.0, 1.0)
        .on_press(TxHandler::new(|tx_state: &mut GpuState, _tx| {
            if let Some(next) = tx_state.pending_phase.take() {
                tx_state.phase = next;
            }
        }));
    col()
        .w_full()
        .h_full()
        .items_start()
        .child(driver)
        .child(render_launcher_padded(
            &state.phase,
            &state.tokens,
            &state.icons,
            None,
        ))
}

#[derive(Clone, Copy)]
pub(super) struct PxRect {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl PxRect {
    pub(super) fn from_pt([x, y, w, h]: [f32; 4], pad_px: i32) -> Self {
        let x0 = (x * SCALE).floor() as i32 - pad_px;
        let y0 = (y * SCALE).floor() as i32 - pad_px;
        let x1 = ((x + w) * SCALE).ceil() as i32 + pad_px;
        let y1 = ((y + h) * SCALE).ceil() as i32 + pad_px;
        Self { x0, y0, x1, y1 }
    }

    fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
}

pub(super) fn pixel_at(buf: &[u8], width: usize, x: i32, y: i32) -> Option<[u8; 4]> {
    if x < 0 || y < 0 {
        return None;
    }
    let idx = (y as usize).checked_mul(width)?.checked_add(x as usize)?;
    let off = idx.checked_mul(4)?;
    Some([
        *buf.get(off)?,
        *buf.get(off + 1)?,
        *buf.get(off + 2)?,
        *buf.get(off + 3)?,
    ])
}

fn chroma([r, g, b, _]: [u8; 4]) -> u8 {
    r.max(g).max(b).saturating_sub(r.min(g).min(b))
}

pub(super) fn color_dist([r, g, b, _]: [u8; 4], [wr, wg, wb]: [u8; 3]) -> i32 {
    (i32::from(r) - i32::from(wr)).abs()
        + (i32::from(g) - i32::from(wg)).abs()
        + (i32::from(b) - i32::from(wb)).abs()
}

fn is_rogue_icon_chroma(px: [u8; 4]) -> bool {
    let [_, _, _, a] = px;
    a >= 16 && chroma(px) >= 65
}

fn collect_excluded_rects(elements: &[ElementInfo], surface: &ElementInfo) -> Vec<PxRect> {
    let mut rects = Vec::new();
    let [sx, _, _, _] = surface.rect;
    for el in elements {
        let [x, _, w, h] = el.rect;
        if w <= 0.0 || h <= 0.0 {
            continue;
        }
        let is_slot_size = (w - ICON_SLOT_SIZE).abs() <= 2.0 && (h - ICON_SLOT_SIZE).abs() <= 2.0;
        let in_icon_col = (x - (sx + 16.0)).abs() <= 2.0;
        let is_special_key = matches!(
            el.key.as_deref(),
            Some("launcher.query.caret" | "launcher.calc.swatch" | "launcher.query.selected")
        );
        if is_special_key || (is_slot_size && in_icon_col) {
            rects.push(PxRect::from_pt(el.rect, 4));
        }
        if el.text.as_deref() == Some("Confirm")
            && el.text_color.is_some_and(|c| c.r > c.g && c.g > c.b)
        {
            rects.push(PxRect::from_pt(el.rect, 4));
        }
        if el.border_color.is_some_and(|c| c.r > c.g && c.g > c.b)
            && (w - (LAUNCHER_WIDTH - 16.0)).abs() <= 4.0
            && (h - 30.0).abs() <= 2.0
        {
            rects.push(PxRect::from_pt(el.rect, 2));
        }
    }
    rects
}

fn check_no_rogue_chroma(
    buf: &[u8],
    width: usize,
    height: usize,
    elements: &[ElementInfo],
    surface: &ElementInfo,
    step_name: &str,
) -> Result<(), Failure> {
    let excluded = collect_excluded_rects(elements, surface);
    let card = PxRect::from_pt(surface.rect, 0);
    let x0 = card.x0.max(0);
    let y0 = card.y0.max(0);
    let x1 = card.x1.min(width as i32);
    let y1 = card.y1.min(height as i32);
    let mut rogue = 0usize;
    let mut first_sample: Option<(i32, i32, [u8; 4])> = None;
    for y in y0..y1 {
        for x in x0..x1 {
            if excluded.iter().any(|r| r.contains(x, y)) {
                continue;
            }
            if let Some(px) = pixel_at(buf, width, x, y)
                && is_rogue_icon_chroma(px)
            {
                rogue += 1;
                if first_sample.is_none() {
                    first_sample = Some((x, y, px));
                }
            }
        }
    }
    assert_true(
        rogue == 0,
        "gpu-no-rogue-icon-bleed",
        format!(
            "{step_name}: found {rogue} rogue icon-chroma pixels outside icon slots (first: {first_sample:?})"
        ),
    )
}

fn check_active_app_icons(
    buf: &[u8],
    width: usize,
    elements: &[ElementInfo],
    phase: &LauncherPhase,
    icon_colors: &BTreeMap<String, [u8; 3]>,
    step_name: &str,
) -> Result<(), Failure> {
    let LauncherPhase::Open { results, .. } = phase else {
        return Ok(());
    };
    for (idx, row) in results.iter().enumerate() {
        let LauncherRow::App(app) = row else {
            continue;
        };
        let Some(&want_rgb) = icon_colors.get(&app.path) else {
            continue;
        };
        let row_key = gary_launcher::result_row_key(idx);
        let row_pos = elements
            .iter()
            .position(|e| e.key.as_deref() == Some(&row_key) && !e.exiting);
        let Some(row_pos) = row_pos else {
            continue;
        };
        let slot_el = elements
            .iter()
            .find(|e| !e.exiting && e.parent == Some(row_pos));
        let Some(slot_el) = slot_el else {
            continue;
        };
        let slot = PxRect::from_pt(slot_el.rect, 0);
        let mut hits = 0usize;
        for y in slot.y0..slot.y1 {
            for x in slot.x0..slot.x1 {
                if let Some(px) = pixel_at(buf, width, x, y)
                    && px[3] >= 200
                    && color_dist(px, want_rgb) <= 45
                {
                    hits += 1;
                }
            }
        }
        assert_true(
            hits >= 40,
            "gpu-active-app-icon-pixels",
            format!(
                "{step_name}: app {} slot had only {hits} matching pixels for {want_rgb:?}",
                app.name
            ),
        )?;
    }
    Ok(())
}

fn linear_to_srgb_u8(c: f32) -> u8 {
    let x = c.clamp(0.0, 1.0);
    let s = if x <= 0.003_130_8 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (s.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn check_empty_caret_pixels(
    buf: &[u8],
    width: usize,
    elements: &[ElementInfo],
    tokens: &ThemeTokens,
    step_name: &str,
) -> Result<(), Failure> {
    let caret = find_by_key(elements, "launcher.query.caret").ok_or_else(|| {
        Failure::assert(
            "gpu-empty-caret-element",
            format!("{step_name}: missing launcher.query.caret"),
        )
    })?;
    let accent = [
        linear_to_srgb_u8(tokens.accent.r),
        linear_to_srgb_u8(tokens.accent.g),
        linear_to_srgb_u8(tokens.accent.b),
    ];
    let rect = PxRect::from_pt(caret.rect, 1);
    let mut accent_hits = 0usize;
    for y in rect.y0..rect.y1 {
        for x in rect.x0..rect.x1 {
            if let Some(px) = pixel_at(buf, width, x, y)
                && px[3] >= 120
                && color_dist(px, accent) <= 40
            {
                accent_hits += 1;
            }
        }
    }
    assert_true(
        accent_hits >= 12,
        "gpu-empty-caret-pixels",
        format!(
            "{step_name}: expected accent caret pixels near {accent:?} inside {:?}, got {accent_hits}",
            caret.rect
        ),
    )
}

fn check_swatch_pixels(
    buf: &[u8],
    width: usize,
    elements: &[ElementInfo],
    want_rgb: [u8; 3],
    step_name: &str,
) -> Result<(), Failure> {
    let swatch = find_by_key(elements, "launcher.calc.swatch").ok_or_else(|| {
        Failure::assert(
            "gpu-swatch-element",
            format!("{step_name}: missing launcher.calc.swatch"),
        )
    })?;
    let rect = PxRect::from_pt(swatch.rect, 0);
    let mut hits = 0usize;
    for y in rect.y0..rect.y1 {
        for x in rect.x0..rect.x1 {
            if let Some(px) = pixel_at(buf, width, x, y)
                && px[3] >= 200
                && color_dist(px, want_rgb) <= 50
            {
                hits += 1;
            }
        }
    }
    assert_true(
        hits >= 40,
        "gpu-swatch-pixels",
        format!(
            "{step_name}: expected orange swatch pixels near {want_rgb:?} inside {:?}, got {hits}",
            swatch.rect
        ),
    )
}

fn check_selection_pill_pixels(
    buf: &[u8],
    width: usize,
    elements: &[ElementInfo],
    tokens: &ThemeTokens,
    step_name: &str,
) -> Result<(), Failure> {
    let sel = find_by_key(elements, "launcher.query.selected").ok_or_else(|| {
        Failure::assert(
            "gpu-selection-element",
            format!("{step_name}: missing launcher.query.selected"),
        )
    })?;
    let accent = [
        linear_to_srgb_u8(tokens.accent.r),
        linear_to_srgb_u8(tokens.accent.g),
        linear_to_srgb_u8(tokens.accent.b),
    ];
    let rect = PxRect::from_pt(sel.rect, 0);
    let mut hits = 0usize;
    for y in rect.y0..rect.y1 {
        for x in rect.x0..rect.x1 {
            if let Some(px) = pixel_at(buf, width, x, y)
                && px[3] >= 120
                && chroma(px) >= 18
                && px[2] >= px[0]
            {
                hits += 1;
            }
        }
    }
    assert_true(
        hits >= 40,
        "gpu-selection-pill-pixels",
        format!(
            "{step_name}: expected accent-tinted selection pixels (accent {accent:?}) inside {:?}, got {hits}",
            sel.rect
        ),
    )
}

fn check_closed_transparent(
    buf: &[u8],
    width: usize,
    height: usize,
    step_name: &str,
) -> Result<(), Failure> {
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            if let Some(px) = pixel_at(buf, width, x, y)
                && px[3] != 0
            {
                return Err(Failure::assert(
                    "gpu-closed-transparent",
                    format!(
                        "{step_name}: closed canvas pixel ({x},{y}) had alpha={}",
                        px[3]
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn render_and_check(
    gpu: &Gpu,
    renderer: &mut Renderer,
    target: &Offscreen,
    rt: &mut Runtime<GpuState>,
    icon_colors: &BTreeMap<String, [u8; 3]>,
    step_name: &str,
    settled: bool,
) -> Result<(), Failure> {
    if settled {
        rt.settle_all();
        let _ = rt.frame(0.0);
    } else {
        let _ = rt.frame(1.0 / 60.0);
    }
    renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, target, rt);
    let buf = target.read(&gpu.device);
    let w = target.width as usize;
    let h = target.height as usize;
    let elements = rt.elements();
    let Some(surface) = find_by_key(&elements, "launcher.surface") else {
        if settled && matches!(rt.state.phase, LauncherPhase::Hidden) {
            return check_closed_transparent(&buf, w, h, step_name);
        }
        return Ok(());
    };
    let mut errs = Vec::new();
    let mut rec = |res: Result<(), Failure>| {
        if let Err(err) = res {
            errs.push(err.to_string());
        }
    };
    rec(check_no_rogue_chroma(
        &buf, w, h, &elements, surface, step_name,
    ));
    if settled {
        rec(check_active_app_icons(
            &buf,
            w,
            &elements,
            &rt.state.phase,
            icon_colors,
            step_name,
        ));
        rec(gpu_shadow::check_outer_shadow_pixels(
            &buf, w, h, surface, step_name,
        ));
        rec(gpu_shadow::check_shadow_hole_and_interior(
            &buf, w, rt, surface, step_name,
        ));
        if let LauncherPhase::Open { query, .. } = &rt.state.phase {
            if query.is_empty() {
                rec(check_empty_caret_pixels(
                    &buf,
                    w,
                    &elements,
                    &rt.state.tokens,
                    step_name,
                ));
            } else if query == "#ff6b35 to rgb" {
                rec(check_swatch_pixels(
                    &buf,
                    w,
                    &elements,
                    [255, 107, 53],
                    step_name,
                ));
            } else if step_name.contains("/cmd_a_select_all/") {
                rec(check_selection_pill_pixels(
                    &buf,
                    w,
                    &elements,
                    &rt.state.tokens,
                    step_name,
                ));
            }
        }
    }
    if !errs.is_empty() {
        return Err(Failure::assert("gpu-step", errs.join("\n")));
    }
    Ok(())
}

pub(super) fn check_gpu_matrix(theme_name: &str, tokens: &ThemeTokens) -> Result<(), Failure> {
    let gpu = Gpu::headless();
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let target = Offscreen::new(
        &gpu.device,
        (CANVAS_W * SCALE) as u32,
        (CANVAS_H * SCALE) as u32,
    );
    let apps = apps_for_preset(AppsPreset::Many);
    let (icons, icon_colors) = sample_app_icons(&apps);
    let mut rt = Runtime::new(
        GpuState {
            phase: LauncherPhase::Hidden,
            pending_phase: None,
            tokens: *tokens,
            icons,
        },
        render_padded_view,
        (CANVAS_W, CANVAS_H),
        Env::new(true, SCALE),
    );
    rt.transparent = true;
    attach_text(&mut rt.text.atlas);
    let _ = rt.frame(1.0 / 60.0);

    let fx = FxRates::parse_frankfurter_json(SAMPLE_FX_JSON, BASE_NOW_UNIX)
        .map_err(|e| Failure::assert("gpu-fx", e))?;
    let mut machine = LauncherMachine::new(apps, FrecencyStore::new());
    drop(machine.step(LauncherEvent::SetFxRates(fx), BASE_NOW_UNIX));
    drop(machine.step(LauncherEvent::SetUtcOffset(0), BASE_NOW_UNIX));

    let mut errors = Vec::new();
    let mut run_step = |label: &str, phase: &LauncherPhase| {
        rt.state.pending_phase = Some(phase.clone());
        rt.click("gpu.driver");
        let mid_name = format!("{theme_name}/{label}/mid");
        if let Err(err) = render_and_check(
            &gpu,
            &mut renderer,
            &target,
            &mut rt,
            &icon_colors,
            &mid_name,
            false,
        ) {
            errors.push(err.to_string());
        }
        let settled_name = format!("{theme_name}/{label}/settled");
        if let Err(err) = render_and_check(
            &gpu,
            &mut renderer,
            &target,
            &mut rt,
            &icon_colors,
            &settled_name,
            true,
        ) {
            errors.push(err.to_string());
        }
    };

    drop(machine.step(LauncherEvent::Open, BASE_NOW_UNIX));
    run_step("empty_open", machine.phase());

    let sequence: [(&str, LauncherEvent); 20] = [
        ("whitespace", LauncherEvent::SetQuery("   ".to_owned())),
        (
            "calculator",
            LauncherEvent::SetQuery("calculator".to_owned()),
        ),
        ("safari", LauncherEvent::SetQuery("safari".to_owned())),
        ("sleep", LauncherEvent::SetQuery("sleep".to_owned())),
        (
            "calculator_again",
            LauncherEvent::SetQuery("calculator".to_owned()),
        ),
        ("sleep_again", LauncherEvent::SetQuery("sleep".to_owned())),
        ("n_multi_icon", LauncherEvent::SetQuery("n".to_owned())),
        (
            "now_in_tokyo",
            LauncherEvent::SetQuery("now in tokyo".to_owned()),
        ),
        ("a_tall_multi_icon", LauncherEvent::SetQuery("a".to_owned())),
        ("sleep_after_a", LauncherEvent::SetQuery("sleep".to_owned())),
        ("restart", LauncherEvent::SetQuery("restart".to_owned())),
        ("restart_confirm", LauncherEvent::Submit),
        ("cmd_a_select_all", LauncherEvent::SelectAll),
        (
            "long_query_89",
            LauncherEvent::SetQuery(LONG_QUERY_89.to_owned()),
        ),
        (
            "math_big",
            LauncherEvent::SetQuery("1000000*123456789".to_owned()),
        ),
        (
            "color_rgb",
            LauncherEvent::SetQuery("#ff6b35 to rgb".to_owned()),
        ),
        (
            "hex_to_bin",
            LauncherEvent::SetQuery("0xff to bin".to_owned()),
        ),
        (
            "unix_to_date",
            LauncherEvent::SetQuery("1700000000 to date".to_owned()),
        ),
        (
            "fx_usd_eur",
            LauncherEvent::SetQuery("100 usd to eur".to_owned()),
        ),
        (
            "no_results",
            LauncherEvent::SetQuery("zzzznonexistent".to_owned()),
        ),
    ];
    for (label, ev) in sequence {
        drop(machine.step(ev, BASE_NOW_UNIX));
        run_step(label, machine.phase());
    }

    drop(machine.step(LauncherEvent::Dismiss, BASE_NOW_UNIX));
    run_step("closed", machine.phase());
    drop(machine.step(LauncherEvent::Open, BASE_NOW_UNIX));
    run_step("reopened", machine.phase());

    if let Err(err) = gpu_shadow::check_tight_canvas_edges(
        &gpu,
        &mut renderer,
        tokens,
        machine.phase(),
        gary_launcher::SEARCH_BAR_HEIGHT,
        &format!("{theme_name}/tight_empty"),
    ) {
        errors.push(err.to_string());
    }
    if let Err(err) = gpu_shadow::check_glass_interior_shadow_neutral(
        &gpu,
        &mut renderer,
        tokens,
        machine.phase(),
        &format!("{theme_name}/interior_shadow_neutral"),
    ) {
        errors.push(err.to_string());
    }

    if !errors.is_empty() {
        return Err(Failure::assert("gpu-matrix", errors.join("\n")));
    }
    Ok(())
}
