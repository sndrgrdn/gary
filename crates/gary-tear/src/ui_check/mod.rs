//! Shared Dark/Light Rune CPU layout and offscreen Metal GPU verifier for Gary Tear models.

mod gpu;

pub(crate) use gpu::{chroma, color_dist, pixel_at, render_to_rgba, solid_pixels};

use std::cell::RefCell;

use gary_config::{Palette, Theme};
use gary_shell::ShellDriver;
use gary_types::PluginId;
use gary_ui::ThemeTokens;
use rune::render::cpu_boot::attach_text;
use rune::{El, ElementInfo, Env, FlexDirection, Runtime, col, el};
use tear_host::Failure;

pub(crate) const BAR_VIEWPORT: (f32, f32) = (1512.0, 32.0);
pub(crate) const PANEL_VIEWPORT: (f32, f32) = (400.0, 640.0);
pub(crate) const OSD_VIEWPORT: (f32, f32) = (360.0, 120.0);
pub(crate) const PANEL_SHADOW_PAD: f32 = 14.0;
pub(crate) const OSD_SHADOW_PAD: f32 = 12.0;
pub(crate) const SCALE: f32 = 2.0;
const SIZE_EPS: f32 = 0.75;

#[derive(Clone, Debug)]
pub(crate) enum SurfaceTarget {
    Bar(usize),
    Surface { plugin: String, surface: String },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct VisualOpts<'a> {
    pub(crate) allow_text_cut: &'a [&'a str],
    pub(crate) allow_marquee: bool,
    pub(crate) check_shadow: bool,
    pub(crate) shadow_pad: f32,
    pub(crate) min_fg_ink: usize,
    pub(crate) allow_empty_surface: bool,
}

impl Default for VisualOpts<'_> {
    fn default() -> Self {
        Self {
            allow_text_cut: &[],
            allow_marquee: false,
            check_shadow: true,
            shadow_pad: PANEL_SHADOW_PAD,
            min_fg_ink: 10,
            allow_empty_surface: false,
        }
    }
}

impl<'a> VisualOpts<'a> {
    pub(crate) const fn bar() -> Self {
        Self {
            allow_text_cut: &[],
            allow_marquee: false,
            check_shadow: false,
            shadow_pad: 0.0,
            min_fg_ink: 6,
            allow_empty_surface: false,
        }
    }

    pub(crate) const fn panel(shadow_pad: f32) -> Self {
        Self {
            allow_text_cut: &[],
            allow_marquee: false,
            check_shadow: true,
            shadow_pad,
            min_fg_ink: 10,
            allow_empty_surface: false,
        }
    }

    pub(crate) const fn osd() -> Self {
        Self::panel(OSD_SHADOW_PAD)
    }

    pub(crate) const fn allow_marquee(mut self, allow: bool) -> Self {
        self.allow_marquee = allow;
        self
    }

    pub(crate) const fn allow_text_cut(mut self, items: &'a [&'a str]) -> Self {
        self.allow_text_cut = items;
        self
    }

    pub(crate) const fn allow_empty(mut self, allow: bool) -> Self {
        self.allow_empty_surface = allow;
        self
    }
}

struct CheckState {
    driver: Option<ShellDriver>,
    target: SurfaceTarget,
}

fn render_target(state: &CheckState, cx: &mut rune::Cx<CheckState>) -> El {
    let Some(driver) = state.driver.as_ref() else {
        return el();
    };
    let content = match &state.target {
        SurfaceTarget::Bar(idx) => driver.render_bar(*idx, cx),
        SurfaceTarget::Surface { plugin, surface } => {
            let Ok(id) = PluginId::parse(plugin) else {
                return el();
            };
            driver.render_surface(&id, surface, cx)
        }
    };
    col().w_full().h_full().items_start().child(content)
}

thread_local! {
    static CHECK_RT: RefCell<Option<Runtime<CheckState>>> = const { RefCell::new(None) };
}

pub(crate) const LIGHT_PALETTE_TOML: &str = "\
background = \"#f5f5f7\"
foreground = \"#1d1d1f\"
accent = \"#0071e3\"
good = \"#1e8e3e\"
warn = \"#b45309\"
bad = \"#c5221f\"
muted = \"#6e6e73\"
surface = \"#ffffff\"
";

pub(crate) fn dark_tokens() -> ThemeTokens {
    ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()))
}

pub(crate) fn light_tokens() -> Result<ThemeTokens, Failure> {
    let palette = Palette::parse_toml(LIGHT_PALETTE_TOML)
        .map_err(|e| Failure::assert("ui-light-palette-parse", e.to_string()))?;
    Ok(ThemeTokens::from_theme(&Theme::from_palette(&palette)))
}

pub(crate) fn assert_true(cond: bool, check: &str, msg: impl Into<String>) -> Result<(), Failure> {
    if cond {
        Ok(())
    } else {
        Err(Failure::assert(check, msg.into()))
    }
}

pub(crate) fn assert_near(check: &str, got: f32, want: f32, eps: f32) -> Result<(), Failure> {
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

pub(crate) fn find_by_key<'a>(elements: &'a [ElementInfo], key: &str) -> Option<&'a ElementInfo> {
    elements
        .iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
}

pub(crate) fn check_rect_sanity(
    elements: &[ElementInfo],
    check_prefix: &str,
    tag: &str,
) -> Result<(), Failure> {
    for el in elements {
        if el.exiting {
            continue;
        }
        let [x, y, w, h] = el.rect;
        if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) {
            return Err(Failure::assert(
                format!("{check_prefix}-finite"),
                format!("{tag}: non-finite rect {el:?}"),
            ));
        }
        if w < 0.0 || h < 0.0 {
            return Err(Failure::assert(
                format!("{check_prefix}-non-negative"),
                format!("{tag}: negative rect {w}x{h} on {:?} ({})", el.key, el.path),
            ));
        }
    }
    Ok(())
}

pub(crate) fn check_row_siblings_non_overlap(
    elements: &[ElementInfo],
    parent_idx: usize,
    eps: f32,
    min_y_overlap: f32,
    check: &str,
    tag: &str,
) -> Result<(), Failure> {
    let mut kids: Vec<(usize, [f32; 4])> = elements
        .iter()
        .enumerate()
        .filter(|(_, k)| !k.exiting && k.parent == Some(parent_idx))
        .filter(|(_, k)| k.rect[2] > 0.0 && k.rect[3] > 0.0)
        .map(|(i, k)| (i, k.rect))
        .collect();
    kids.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
    for pair in kids.windows(2) {
        let (ia, a) = pair[0];
        let (ib, b) = pair[1];
        let y_overlap = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
        let x_overlap = (a[0] + a[2]) - b[0];
        if y_overlap >= min_y_overlap && x_overlap > eps {
            return Err(Failure::assert(
                check,
                format!(
                    "{tag}: siblings overlap by {x_overlap:.2}pt: {:?} ({a:?}) vs {:?} ({b:?})",
                    elements[ia].key, elements[ib].key
                ),
            ));
        }
    }
    Ok(())
}

pub(crate) fn check_surface_visuals(
    driver_slot: &mut Option<ShellDriver>,
    target: SurfaceTarget,
    viewport: (f32, f32),
    opts: &VisualOpts<'_>,
    tag: &str,
) -> Result<Vec<ElementInfo>, Failure> {
    let Some(orig_driver) = driver_slot.take() else {
        return Err(Failure::assert("ui-check-missing-driver", tag));
    };
    let (res, restored) = run_both_themes(orig_driver, target, viewport, opts, tag);
    *driver_slot = Some(restored);
    res
}

pub(crate) fn check_surface_layout_only(
    driver_slot: &mut Option<ShellDriver>,
    target: SurfaceTarget,
    viewport: (f32, f32),
    opts: &VisualOpts<'_>,
    tag: &str,
) -> Result<Vec<ElementInfo>, Failure> {
    let Some(orig_driver) = driver_slot.take() else {
        return Err(Failure::assert("ui-check-missing-driver", tag));
    };
    let (res, restored) = run_layout_dark(orig_driver, target, viewport, opts, tag);
    *driver_slot = Some(restored);
    res
}

fn run_layout_dark(
    mut driver: ShellDriver,
    target: SurfaceTarget,
    viewport: (f32, f32),
    opts: &VisualOpts<'_>,
    tag: &str,
) -> (Result<Vec<ElementInfo>, Failure>, ShellDriver) {
    let orig_tokens = driver.swap_theme_tokens(dark_tokens());
    let mut returned = None;
    let out = CHECK_RT.with(|cell| {
        let mut slot = cell.borrow_mut();
        let rt = slot.get_or_insert_with(|| {
            let mut rt = Runtime::new(
                CheckState {
                    driver: None,
                    target: target.clone(),
                },
                render_target,
                viewport,
                Env::new(true, SCALE),
            );
            rt.transparent = true;
            attach_text(&mut rt.text.atlas);
            rt
        });
        rt.set_viewport(viewport, SCALE);
        rt.state.target = target;
        rt.state.driver = Some(driver);
        rt.invalidate();
        rt.settle_all();
        let _ = rt.frame(0.0);
        let elements = rt.elements();
        let card = find_card_rect(&elements, opts, viewport);
        let check = match card {
            Some(rect) => check_layout(&elements, rect, opts, tag).map(|()| elements),
            None if opts.allow_empty_surface => Ok(elements),
            None => Err(Failure::assert(
                "ui-card-missing",
                format!("{tag}: no visible card"),
            )),
        };
        returned = rt.state.driver.take();
        check
    });
    let mut d = match returned {
        Some(d) => d,
        None => {
            #[expect(
                clippy::panic,
                reason = "CHECK_RT invariant preserves moved ShellDriver"
            )]
            {
                panic!("ui_check lost ShellDriver");
            }
        }
    };
    let _ = d.swap_theme_tokens(orig_tokens);
    (out, d)
}

fn run_both_themes(
    mut driver: ShellDriver,
    target: SurfaceTarget,
    viewport: (f32, f32),
    opts: &VisualOpts<'_>,
    tag: &str,
) -> (Result<Vec<ElementInfo>, Failure>, ShellDriver) {
    let orig_tokens = driver.swap_theme_tokens(dark_tokens());
    let mut returned_driver = Some(driver);
    let mut dark_elements = Vec::new();
    let mut dark_lum: Option<f32> = None;
    let mut light_lum: Option<f32> = None;
    let mut errors = Vec::new();

    let light = match light_tokens() {
        Ok(tokens) => tokens,
        Err(err) => {
            let mut d = returned_driver.unwrap_or_else(|| {
                #[expect(clippy::panic, reason = "driver was just moved into returned_driver")]
                {
                    panic!("ui_check lost ShellDriver");
                }
            });
            let _ = d.swap_theme_tokens(orig_tokens);
            return (Err(err), d);
        }
    };
    for (theme_name, tokens) in [("dark", dark_tokens()), ("light", light)] {
        let Some(mut d) = returned_driver.take() else {
            errors.push(format!("{tag}/{theme_name}: lost driver"));
            break;
        };
        let _ = d.swap_theme_tokens(tokens);
        let step_tag = format!("{tag}/{theme_name}");
        let res = CHECK_RT.with(|cell| {
            let mut slot = cell.borrow_mut();
            let rt = slot.get_or_insert_with(|| {
                let mut rt = Runtime::new(
                    CheckState {
                        driver: None,
                        target: target.clone(),
                    },
                    render_target,
                    viewport,
                    Env::new(true, SCALE),
                );
                rt.transparent = true;
                attach_text(&mut rt.text.atlas);
                rt
            });
            rt.set_viewport(viewport, SCALE);
            rt.state.target = target.clone();
            rt.state.driver = Some(d);
            rt.invalidate();
            let _ = rt.frame(1.0 / 60.0);
            let mid_res =
                gpu::render_and_check_gpu(rt, viewport, opts, &format!("{step_tag}/mid"), false);
            rt.settle_all();
            let _ = rt.frame(0.0);
            let elements = rt.elements();
            let card = find_card_rect(&elements, opts, viewport);
            let layout_res = match card {
                Some(rect) => check_layout(&elements, rect, opts, &step_tag),
                None if opts.allow_empty_surface => Ok(()),
                None => Err(Failure::assert(
                    "ui-card-missing",
                    format!("{step_tag}: no visible card"),
                )),
            };
            let settled_res =
                gpu::render_and_check_gpu(rt, viewport, opts, &format!("{step_tag}/settled"), true);
            let d_back = rt.state.driver.take();
            (d_back, elements, mid_res, layout_res, settled_res)
        });
        returned_driver = res.0;
        if theme_name == "dark" {
            dark_elements = res.1;
        }
        if let Err(e) = res.2 {
            errors.push(e.to_string());
        }
        if let Err(e) = res.3 {
            errors.push(e.to_string());
        }
        match res.4 {
            Ok(lum) => {
                if theme_name == "dark" {
                    dark_lum = lum;
                } else {
                    light_lum = lum;
                }
            }
            Err(e) => errors.push(e.to_string()),
        }
    }

    let has_content = !opts.allow_empty_surface
        || dark_elements
            .iter()
            .any(|e| e.text.is_some() || e.role == "image");
    if has_content && let (Some(dl), Some(ll)) = (dark_lum, light_lum) {
        if opts.check_shadow && dl >= ll {
            errors.push(format!(
                "{tag}: expected dark card mean luminance ({dl:.1}) < light ({ll:.1})"
            ));
        } else if !opts.check_shadow && dl <= ll {
            errors.push(format!(
                "{tag}: expected dark bar ink luminance ({dl:.1}) > light ({ll:.1})"
            ));
        }
    }

    let mut d = match returned_driver {
        Some(d) => d,
        None => {
            #[expect(
                clippy::panic,
                reason = "CHECK_RT invariant preserves moved ShellDriver"
            )]
            {
                panic!("ui_check lost ShellDriver");
            }
        }
    };
    let _ = d.swap_theme_tokens(orig_tokens);
    let out = if errors.is_empty() {
        Ok(dark_elements)
    } else {
        Err(Failure::assert("ui-check", errors.join("\n")))
    };
    (out, d)
}

pub(super) fn find_card_rect(
    elements: &[ElementInfo],
    opts: &VisualOpts<'_>,
    viewport: (f32, f32),
) -> Option<[f32; 4]> {
    if !opts.check_shadow {
        return Some([0.0, 0.0, viewport.0, viewport.1]);
    }
    let pad = opts.shadow_pad;
    elements
        .iter()
        .find(|e| {
            !e.exiting
                && (e.rect[0] - pad).abs() <= 1.0
                && (e.rect[1] - pad).abs() <= 1.0
                && e.rect[2] > 10.0
                && e.rect[3] > 10.0
        })
        .map(|e| e.rect)
}

fn in_marquee_subtree(elements: &[ElementInfo], mut idx: usize) -> bool {
    while let Some(el) = elements.get(idx) {
        if el.key.as_deref().is_some_and(|k| k.starts_with("marquee:")) {
            return true;
        }
        let Some(p) = el.parent else { break };
        idx = p;
    }
    false
}

fn in_scroll_y_subtree(elements: &[ElementInfo], mut idx: usize) -> bool {
    while let Some(p) = elements.get(idx).and_then(|e| e.parent) {
        if elements.get(p).is_some_and(|e| e.scroll_axes[1]) {
            return true;
        }
        idx = p;
    }
    false
}

fn check_layout(
    elements: &[ElementInfo],
    card_rect: [f32; 4],
    opts: &VisualOpts<'_>,
    tag: &str,
) -> Result<(), Failure> {
    check_rect_sanity(elements, "ui-rect", tag)?;
    let [cx, cy, cw, ch] = card_rect;
    for (idx, el) in elements.iter().enumerate() {
        if el.exiting {
            continue;
        }
        let [x, y, w, h] = el.rect;
        if let Some(txt) = el.text.as_deref()
            && el.text_cut
        {
            let allowed = opts.allow_text_cut.contains(&txt)
                || (opts.allow_marquee && in_marquee_subtree(elements, idx));
            if !allowed {
                return Err(Failure::assert(
                    "ui-text-cut",
                    format!("{tag}: truncated text {txt:?} at {:?}", el.rect),
                ));
            }
        }
        let skip_containment = el.parent.is_none()
            || (opts.check_shadow && x == 0.0 && y == 0.0)
            || (opts.allow_marquee && in_marquee_subtree(elements, idx));
        if !skip_containment && w > 0.0 && h > 0.0 {
            let rel_x = x - cx;
            let rel_y = y - cy;
            if rel_x < -SIZE_EPS || rel_x + w > cw + SIZE_EPS {
                return Err(Failure::assert(
                    "ui-child-contained-x",
                    format!(
                        "{tag}: {:?} ({}) x=[{rel_x:.1}..{:.1}] escapes card width {cw:.1}",
                        el.key,
                        el.path,
                        rel_x + w
                    ),
                ));
            }
            if !in_scroll_y_subtree(elements, idx)
                && (rel_y < -SIZE_EPS || rel_y + h > ch + SIZE_EPS)
            {
                return Err(Failure::assert(
                    "ui-child-contained-y",
                    format!(
                        "{tag}: {:?} ({}) y=[{rel_y:.1}..{:.1}] escapes card height {ch:.1}",
                        el.key,
                        el.path,
                        rel_y + h
                    ),
                ));
            }
        }
        if el
            .layout
            .as_ref()
            .is_some_and(|l| matches!(l.direction, FlexDirection::Row))
            && !(opts.allow_marquee && in_marquee_subtree(elements, idx))
        {
            check_row_siblings_non_overlap(
                elements,
                idx,
                SIZE_EPS,
                4.0,
                "ui-row-sibling-overlap",
                tag,
            )?;
        }
    }
    Ok(())
}

pub(crate) fn assert_no_bounce(
    tag: &str,
    before: &[ElementInfo],
    after: &[ElementInfo],
) -> Result<(), Failure> {
    let filt = |els: &[ElementInfo]| -> Vec<(String, [f32; 4])> {
        els.iter()
            .enumerate()
            .filter(|(i, e)| !e.exiting && !in_marquee_subtree(els, *i))
            .map(|(_, e)| {
                let id = e
                    .key
                    .clone()
                    .or_else(|| e.label.clone())
                    .unwrap_or_else(|| format!("{}@{}", e.role, e.path));
                (id, e.rect)
            })
            .collect()
    };
    let a = filt(before);
    let b = filt(after);
    if a.len() != b.len() {
        return Err(Failure::mismatch(tag, a.len(), b.len()));
    }
    for ((ka, ra), (kb, rb)) in a.iter().zip(b.iter()) {
        if ka != kb {
            return Err(Failure::mismatch(tag, ka.clone(), kb.clone()));
        }
        if (0..4).any(|i| (ra[i] - rb[i]).abs() > 0.25) {
            return Err(Failure::assert(
                tag,
                format!("{ka} bounced: {ra:?} -> {rb:?}"),
            ));
        }
    }
    Ok(())
}
