//! Headless Rune layout and offscreen Metal GPU visual checks for `gary_launcher`.

mod gpu_check;
mod layout_check;
mod matrix_check;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use gary_config::{Palette, Theme};
use gary_launcher::{AppEntry, BuiltInCommand, LauncherPhase, LauncherRow};
use gary_ui::ThemeTokens;
use rune::{ElementInfo, Pixels};
use tear_host::Failure;

use super::actions::AppsPreset;
use super::utc_label;

pub(super) fn check_rendered_frame(phase: &LauncherPhase, ctx: RenderCtx) -> Result<(), Failure> {
    layout_check::check_rendered_frame(phase, ctx)
}

pub(super) const VIEWPORT_HEIGHT: f32 = 900.0;
pub(super) const MAX_CARD_HEIGHT: f32 = 520.0;
pub(super) const SIZE_EPS: f32 = 0.5;
pub(super) const ROW_HEIGHT: f32 = 30.0;
pub(super) const ICON_SLOT_SIZE: f32 = 18.0;
pub(super) const ICON_PX_DIM: u32 = 36;
pub(super) const SCALE: f32 = 2.0;

pub(super) const DISTINCT_ICON_COLORS: [[u8; 3]; 7] = [
    [255, 0, 0],
    [0, 110, 255],
    [0, 235, 0],
    [255, 0, 255],
    [0, 230, 230],
    [245, 230, 0],
    [170, 0, 255],
];

static MATRIX_CHECKED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
pub(super) struct RenderCtx {
    pub(super) now_unix: u64,
    pub(super) utc_offset_secs: i32,
    pub(super) fx_loaded: bool,
    pub(super) apps_preset: AppsPreset,
}

pub(super) fn dark_tokens() -> ThemeTokens {
    ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()))
}

pub(super) fn light_tokens() -> ThemeTokens {
    let raw = "\
background = \"#f5f5f7\"
foreground = \"#1d1d1f\"
accent = \"#0071e3\"
good = \"#1e8e3e\"
warn = \"#b45309\"
bad = \"#c5221f\"
muted = \"#6e6e73\"
surface = \"#ffffff\"
";
    let palette = Palette::parse_toml(raw).unwrap_or_else(|_| Palette::default());
    ThemeTokens::from_theme(&Theme::from_palette(&palette))
}

pub(super) fn icon_color_for_index(idx: usize) -> [u8; 3] {
    DISTINCT_ICON_COLORS[idx % DISTINCT_ICON_COLORS.len()]
}

pub(super) fn solid_icon_pixels([r, g, b]: [u8; 3]) -> Pixels {
    let count = (ICON_PX_DIM as usize) * (ICON_PX_DIM as usize);
    let mut rgba = Vec::with_capacity(count * 4);
    for _ in 0..count {
        rgba.extend_from_slice(&[r, g, b, 255]);
    }
    Pixels::from_rgba(ICON_PX_DIM, ICON_PX_DIM, rgba)
}

pub(super) fn sample_app_icons(
    apps: &[AppEntry],
) -> (BTreeMap<String, Pixels>, BTreeMap<String, [u8; 3]>) {
    let mut icons = BTreeMap::new();
    let mut colors = BTreeMap::new();
    for (idx, app) in apps.iter().enumerate() {
        let rgb = icon_color_for_index(idx);
        icons.insert(app.path.clone(), solid_icon_pixels(rgb));
        colors.insert(app.path.clone(), rgb);
    }
    (icons, colors)
}

pub(super) fn icons_for_results(
    results: &[LauncherRow],
) -> (BTreeMap<String, Pixels>, BTreeMap<String, [u8; 3]>) {
    let mut icons = BTreeMap::new();
    let mut colors = BTreeMap::new();
    for (idx, row) in results.iter().enumerate() {
        if let LauncherRow::App(app) = row {
            let rgb = icon_color_for_index(idx);
            icons.insert(app.path.clone(), solid_icon_pixels(rgb));
            colors.insert(app.path.clone(), rgb);
        }
    }
    (icons, colors)
}

pub(super) fn assert_true(cond: bool, check: &str, msg: impl Into<String>) -> Result<(), Failure> {
    if cond {
        Ok(())
    } else {
        Err(Failure::assert(check, msg.into()))
    }
}

pub(super) fn assert_near(check: &str, got: f32, want: f32, eps: f32) -> Result<(), Failure> {
    if got.is_finite() && (got - want).abs() <= eps {
        Ok(())
    } else {
        Err(Failure::mismatch(
            check,
            format!("{want} (±{eps})"),
            format!("{got}"),
        ))
    }
}

pub(super) fn count_by_key(elements: &[ElementInfo], key: &str) -> usize {
    elements
        .iter()
        .filter(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .count()
}

pub(super) fn find_by_key<'a>(elements: &'a [ElementInfo], key: &str) -> Option<&'a ElementInfo> {
    elements
        .iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
}

pub(super) fn has_text(elements: &[ElementInfo], target: &str) -> bool {
    elements
        .iter()
        .any(|e| !e.exiting && e.text.as_deref() == Some(target))
}

pub(super) fn find_subtree_text<'a>(
    elements: &'a [ElementInfo],
    root_key: &str,
    target: &str,
) -> Option<&'a ElementInfo> {
    let root_idx = elements
        .iter()
        .position(|e| e.key.as_deref() == Some(root_key) && !e.exiting)?;
    let mut stack = vec![root_idx];
    while let Some(idx) = stack.pop() {
        if let Some(el) = elements.get(idx)
            && !el.exiting
            && el.text.as_deref() == Some(target)
        {
            return Some(el);
        }
        for (child_idx, el) in elements.iter().enumerate() {
            if el.parent == Some(idx) && !el.exiting {
                stack.push(child_idx);
            }
        }
    }
    None
}

pub(super) fn subtree_indices(elements: &[ElementInfo], root_key: &str) -> Vec<usize> {
    let Some(root_idx) = elements
        .iter()
        .position(|e| e.key.as_deref() == Some(root_key) && !e.exiting)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut stack = vec![root_idx];
    while let Some(idx) = stack.pop() {
        out.push(idx);
        for (child_idx, el) in elements.iter().enumerate() {
            if el.parent == Some(idx) && !el.exiting {
                stack.push(child_idx);
            }
        }
    }
    out
}

pub(super) fn is_descendant_of(
    elements: &[ElementInfo],
    mut idx: usize,
    ancestor_idx: usize,
) -> bool {
    while let Some(parent) = elements.get(idx).and_then(|e| e.parent) {
        if parent == ancestor_idx {
            return true;
        }
        idx = parent;
    }
    false
}

pub(super) fn assert_subtree_text_not_cut(
    elements: &[ElementInfo],
    root_key: &str,
    target: &str,
    check: &str,
) -> Result<(), Failure> {
    let el = find_subtree_text(elements, root_key, target)
        .ok_or_else(|| Failure::assert(check, format!("expected {target:?} in {root_key}")))?;
    assert_true(
        !el.text_cut,
        check,
        format!("text {target:?} was truncated in {root_key}"),
    )
}

pub(super) fn expected_footer_hints(
    results: &[LauncherRow],
    selected: usize,
    confirming: Option<BuiltInCommand>,
) -> Vec<(&'static str, &'static str)> {
    if results.is_empty() {
        return vec![("Esc", "Close")];
    }
    let mut hints = vec![("↑↓", "Navigate")];
    let primary = match results.get(selected) {
        Some(LauncherRow::Command(cmd)) if confirming == Some(*cmd) => ("↩", "Confirm"),
        _ => ("↩", "Open"),
    };
    hints.push(primary);
    if matches!(results.get(selected), Some(LauncherRow::App(_))) {
        hints.push(("⌘↩", "Reveal"));
    }
    hints.push(("⌘C", "Copy"));
    hints.push(("Esc", "Close"));
    hints
}

pub(super) fn tokyo_clock_label(now_unix: u64) -> String {
    let tod_mins = i64::try_from(now_unix).unwrap_or(0).rem_euclid(86_400) / 60;
    let wrapped = (tod_mins + 9 * 60).rem_euclid(1_440);
    format!("{:02}:{:02} JST", wrapped / 60, wrapped % 60)
}

pub(super) fn expected_calc_display(
    query: &str,
    now_unix: u64,
    utc_offset_secs: i32,
    fx_loaded: bool,
) -> Option<String> {
    let out = match query {
        "0.1 + 0.2" => "0.3".to_owned(),
        "15% of 240" => "36".to_owned(),
        "2^10" => "1024".to_owned(),
        "sqrt(144)" => "12".to_owned(),
        "0xFF + 1" => "256".to_owned(),
        "1000000*123456789" => "123456789000000".to_owned(),
        "100 km to mi" => "62.1371 mi".to_owned(),
        "0 c to f" => "32 °F".to_owned(),
        "100 c to f" => "212 °F".to_owned(),
        "1024 mib to gib" => "1 GiB".to_owned(),
        "16 px to rem" => "1 rem".to_owned(),
        "255 to hex" => "0xFF".to_owned(),
        "0xff to bin" => "0b11111111".to_owned(),
        "#ff5500 to rgb" => "rgb(255, 85, 0)".to_owned(),
        "#ff6b35 to rgb" => "rgb(255, 107, 53)".to_owned(),
        "1700000000 to date" => {
            let offset = i64::from(utc_offset_secs);
            let local = 1_700_000_000_i64 + offset;
            let days = local.div_euclid(86_400);
            let sod = local.rem_euclid(86_400);
            let (year, month, day) = civil_from_days(days);
            format!(
                "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} {}",
                sod / 3_600,
                (sod % 3_600) / 60,
                sod % 60,
                utc_label(utc_offset_secs)
            )
        }
        "now in tokyo" => tokyo_clock_label(now_unix),
        "100 usd to eur" if fx_loaded => "90.91 EUR".to_owned(),
        _ => return None,
    };
    Some(out)
}

pub(super) fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d)
}

pub(super) fn check_render_matrix_once() -> Result<(), Failure> {
    if MATRIX_CHECKED.load(Ordering::Relaxed) {
        return Ok(());
    }
    let mut errors = Vec::new();
    for (theme_name, tokens) in [("dark", dark_tokens()), ("light", light_tokens())] {
        if let Err(err) = matrix_check::check_layout_matrix(theme_name, &tokens) {
            errors.push(format!("[layout:{theme_name}] {err}"));
        }
        if let Err(err) = gpu_check::check_gpu_matrix(theme_name, &tokens) {
            errors.push(format!("[gpu:{theme_name}] {err}"));
        }
    }
    if !errors.is_empty() {
        return Err(Failure::assert("render-matrix", errors.join("\n")));
    }
    MATRIX_CHECKED.store(true, Ordering::Relaxed);
    Ok(())
}
