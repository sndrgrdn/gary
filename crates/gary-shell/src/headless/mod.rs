//! Native headless Rune layout inspection and CPU PNG rasterization.
//!
//! Runs Rune's real layout, text shaping, and `CpuPainter` rasterizer in-process with zero GPU
//! setup, zero WindowServer, and zero Screen Recording permission. Shared by `gary tree`,
//! `gary capture`, and headless layout regression tests.

mod interact;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use gary_types::{InvariantViolation, ensure};
use gary_ui::ThemeTokens;
use rune::render::cpu_boot::{CpuPainter, Scene, Target, attach_text};
use rune::{Color, Cx, El, ElementInfo, Env, Runtime, col, encode_png_rgba8, row};
use serde::Serialize;

use crate::driver::RenderCtx;
use crate::ui_lower::{ArtworkCache, IconCache, SymbolResolver};

pub(crate) use interact::{HeadlessInteraction, InteractionOutcome};

/// Per-frame rendering options for internal headless Rune passes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FrameOptions {
    pub scale: f32,
    pub dark: bool,
    pub render_png: bool,
    pub collect_elements: bool,
}

/// Resolved typography for a rendered text element.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadlessFont {
    pub family: Option<String>,
    pub size: f32,
    pub weight: f32,
    pub line_height: f32,
    pub italic: bool,
}

/// One laid-out element extracted from a headless Rune frame.
#[derive(Debug, Clone, PartialEq)]
pub struct HeadlessElement {
    pub path: String,
    pub key: Option<String>,
    pub test_id: Option<String>,
    pub role: &'static str,
    pub label: Option<String>,
    pub text: Option<String>,
    pub rect: [f32; 4],
    pub visible: [f32; 4],
    pub opacity: f32,
    pub parent: Option<usize>,
    pub fill: Option<String>,
    pub text_color: Option<String>,
    pub font: Option<HeadlessFont>,
    pub text_cut: bool,
    pub clips: bool,
    pub disabled: bool,
    pub focused: bool,
}

impl HeadlessElement {
    fn from_rune(info: &ElementInfo) -> Self {
        let fill = info
            .effective_fill
            .filter(|c| c.a > 0.0)
            .map(linear_color_to_hex);
        let text_color = info
            .text_color
            .filter(|c| c.a > 0.0)
            .map(linear_color_to_hex);
        let font = info.text_style.as_ref().map(|s| HeadlessFont {
            family: s.family.clone(),
            size: s.size,
            weight: s.weight,
            line_height: s.line_height,
            italic: s.italic,
        });
        Self {
            path: info.path.clone(),
            key: info.key.clone(),
            test_id: info.test_id.clone(),
            role: info.role,
            label: info.label.clone(),
            text: info.text.clone(),
            rect: info.rect,
            visible: info.visible,
            opacity: info.opacity * info.layer_opacity,
            parent: info.parent,
            fill,
            text_color,
            font,
            text_cut: info.text_cut,
            clips: info.clips,
            disabled: info.disabled,
            focused: info.focused,
        }
    }

    /// Serializes this element to a compact camelCase JSON object.
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        const fn is_false(v: &bool) -> bool {
            !*v
        }

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct HeadlessElementJson<'a> {
            path: &'a str,
            role: &'static str,
            rect: [f32; 4],
            #[serde(skip_serializing_if = "Option::is_none")]
            visible: Option<[f32; 4]>,
            #[serde(skip_serializing_if = "Option::is_none")]
            key: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            test_id: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            label: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            text: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            parent: Option<usize>,
            #[serde(skip_serializing_if = "Option::is_none")]
            opacity: Option<f32>,
            #[serde(skip_serializing_if = "Option::is_none")]
            fill: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            text_color: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            font: Option<&'a HeadlessFont>,
            #[serde(skip_serializing_if = "is_false")]
            text_cut: bool,
            #[serde(skip_serializing_if = "is_false")]
            clips: bool,
            #[serde(skip_serializing_if = "is_false")]
            disabled: bool,
            #[serde(skip_serializing_if = "is_false")]
            focused: bool,
        }

        let view = HeadlessElementJson {
            path: &self.path,
            role: self.role,
            rect: self.rect,
            visible: (self.visible != self.rect).then_some(self.visible),
            key: self.key.as_deref(),
            test_id: self.test_id.as_deref(),
            label: self.label.as_deref(),
            text: self.text.as_deref(),
            parent: self.parent,
            opacity: ((self.opacity - 1.0).abs() > 1e-3).then_some(self.opacity),
            fill: self.fill.as_deref(),
            text_color: self.text_color.as_deref(),
            font: self.font.as_ref(),
            text_cut: self.text_cut,
            clips: self.clips,
            disabled: self.disabled,
            focused: self.focused,
        };
        serde_json::to_value(view).unwrap_or(serde_json::Value::Null)
    }
}

/// Owned snapshot of one plugin surface ready for headless Rune rendering.
pub(crate) struct SurfaceSnapshot {
    pub(crate) runtime: crate::driver::SlotRuntime,
    pub(crate) surface: String,
    pub(crate) tokens: ThemeTokens,
    pub(crate) artwork_url: Option<String>,
}

/// Output of one headless Rune layout + optional CPU PNG render pass.
#[derive(Debug, Clone)]
pub struct HeadlessFrame {
    pub logical_size: (f32, f32),
    pub pixel_size: (u32, u32),
    pub scale: f32,
    pub element_count: usize,
    pub elements: Vec<HeadlessElement>,
    pub overflow_warnings: Vec<String>,
    pub png: Option<Vec<u8>>,
}

fn normalize_frame_size(logical_size: (f32, f32), scale: f32) -> ((f32, f32), f32, (u32, u32)) {
    let w = if logical_size.0.is_finite() {
        logical_size.0.max(1.0)
    } else {
        1.0
    };
    let h = if logical_size.1.is_finite() {
        logical_size.1.max(1.0)
    } else {
        1.0
    };
    let scale = if scale.is_finite() {
        scale.clamp(1.0, 4.0)
    } else {
        2.0
    };
    let wp = (w * scale).round().max(1.0) as u32;
    let hp = (h * scale).round().max(1.0) as u32;
    ((w, h), scale, (wp, hp))
}

type HeadlessViewBuilder = Box<dyn Fn(&mut Cx<CachedHeadlessState>) -> El>;

pub(super) struct CachedHeadlessState {
    builder: Option<HeadlessViewBuilder>,
}

fn cached_headless_view(state: &CachedHeadlessState, cx: &mut Cx<CachedHeadlessState>) -> El {
    state
        .builder
        .as_ref()
        .map_or_else(rune::el, |build| build(cx))
}

struct CachedRuntime {
    rt: Runtime<CachedHeadlessState>,
    text_attached: bool,
}

/// Reusable single-threaded headless Rune engine owned by [`crate::driver::ShellDriver`].
#[derive(Default)]
pub(crate) struct HeadlessEngine {
    cached: Option<CachedRuntime>,
    interactive: BTreeMap<String, CachedRuntime>,
    pub(super) symbols: Option<SymbolResolver>,
    pub(super) artwork_cache: Option<Rc<RefCell<ArtworkCache>>>,
    pub(super) icon_cache: Option<Rc<RefCell<IconCache>>>,
}

impl HeadlessEngine {
    pub(crate) fn with_assets(
        symbols: Option<SymbolResolver>,
        artwork_cache: Option<Rc<RefCell<ArtworkCache>>>,
        icon_cache: Option<Rc<RefCell<IconCache>>>,
    ) -> Self {
        Self {
            cached: None,
            interactive: BTreeMap::new(),
            symbols,
            artwork_cache,
            icon_cache,
        }
    }

    pub(crate) fn clear_interactive(&mut self) {
        self.interactive.clear();
    }

    pub(crate) fn evict_plugin(&mut self, plugin: &gary_types::PluginId) {
        let prefix = format!("{}:", plugin.as_str());
        self.interactive.retain(|k, _| !k.starts_with(&prefix));
        self.interactive.remove("builtin.bar");
    }

    pub(crate) fn check_invariants(&self) -> Result<(), InvariantViolation> {
        if let Some(cached) = &self.cached {
            ensure(cached.rt.state.builder.is_none(), "HeadlessEngine", || {
                "cached headless runtime retained a stale view builder".to_owned()
            })?;
        }
        for (key, entry) in &self.interactive {
            ensure(entry.rt.state.builder.is_none(), "HeadlessEngine", || {
                format!("interactive runtime {key:?} retained a stale view builder")
            })?;
        }
        if let Some(cache) = &self.artwork_cache {
            match cache.try_borrow() {
                Ok(guard) => guard.check_invariants()?,
                Err(_) => {
                    return Err(InvariantViolation::new(
                        "HeadlessEngine",
                        "artwork cache is mutably borrowed during check_invariants",
                    ));
                }
            }
        }
        if let Some(cache) = &self.icon_cache {
            match cache.try_borrow() {
                Ok(guard) => guard.check_invariants()?,
                Err(_) => {
                    return Err(InvariantViolation::new(
                        "HeadlessEngine",
                        "icon cache is mutably borrowed during check_invariants",
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) fn with_runtime<R>(
        &mut self,
        logical_size: (f32, f32),
        scale: f32,
        dark: bool,
        need_text_atlas: bool,
        builder: HeadlessViewBuilder,
        f: impl FnOnce(&mut Runtime<CachedHeadlessState>) -> R,
    ) -> R {
        let entry = self
            .cached
            .get_or_insert_with(|| new_cached_runtime(logical_size, scale, dark));
        drive_runtime(
            entry,
            logical_size,
            scale,
            dark,
            need_text_atlas,
            builder,
            f,
        )
    }

    pub(super) fn with_interactive_runtime<R>(
        &mut self,
        target_key: String,
        logical_size: (f32, f32),
        scale: f32,
        dark: bool,
        builder: HeadlessViewBuilder,
        f: impl FnOnce(&mut Runtime<CachedHeadlessState>) -> R,
    ) -> R {
        let entry = self
            .interactive
            .entry(target_key)
            .or_insert_with(|| new_cached_runtime(logical_size, scale, dark));
        drive_runtime(entry, logical_size, scale, dark, false, builder, f)
    }

    pub(crate) fn render_bar(
        &mut self,
        bar: crate::bar_layout::BarSnapshot,
        opts: FrameOptions,
    ) -> Result<HeadlessFrame, String> {
        let size = (bar.display.frame.size.width as f32, bar.height);
        let ((w, h), scale, pixel_size) = normalize_frame_size(size, opts.scale);
        let live_hover = !opts.render_png && self.interactive.contains_key("builtin.bar");
        let entry = if live_hover {
            self.interactive.get_mut("builtin.bar")
        } else {
            None
        };
        let entry = entry.unwrap_or_else(|| {
            self.cached
                .get_or_insert_with(|| new_cached_runtime((w, h), scale, opts.dark))
        });
        drive_runtime(
            entry,
            (w, h),
            scale,
            opts.dark,
            opts.render_png,
            Box::new(move |cx| {
                if live_hover {
                    bar.render_with_sinks(cx, |_| None)
                } else {
                    bar.render(cx)
                }
            }),
            |rt| {
                collect_frame(
                    rt,
                    (w, h),
                    pixel_size,
                    scale,
                    opts.render_png,
                    opts.collect_elements,
                )
            },
        )
    }

    pub(crate) fn render_surface(
        &mut self,
        target_key: &str,
        snapshot: SurfaceSnapshot,
        logical_size: (f32, f32),
        opts: FrameOptions,
    ) -> Result<HeadlessFrame, String> {
        let ((w, h), scale, pixel_size) = normalize_frame_size(logical_size, opts.scale);
        let symbols = self.symbols.clone();
        let artwork_cache = self.artwork_cache.clone();
        let icon_cache = self.icon_cache.clone();
        let live_hover = !opts.render_png && self.interactive.contains_key(target_key);
        let hovered_override = (!live_hover).then(|| snapshot.runtime.hovered_marquees_snapshot());
        let entry = if live_hover {
            self.interactive.get_mut(target_key)
        } else {
            None
        };
        let entry = entry.unwrap_or_else(|| {
            self.cached
                .get_or_insert_with(|| new_cached_runtime((w, h), scale, opts.dark))
        });
        drive_runtime(
            entry,
            (w, h),
            scale,
            opts.dark,
            opts.render_png,
            Box::new(move |_cx| {
                let hovered = hovered_override
                    .as_ref()
                    .unwrap_or_else(|| snapshot.runtime.hovered_marquees());
                surface_root(
                    &snapshot,
                    None,
                    symbols.as_ref(),
                    artwork_cache.as_ref(),
                    icon_cache.as_ref(),
                    Some(hovered),
                )
            }),
            |rt| {
                collect_frame(
                    rt,
                    (w, h),
                    pixel_size,
                    scale,
                    opts.render_png,
                    opts.collect_elements,
                )
            },
        )
    }

    pub(crate) fn measure_bar_widget_rects(
        &mut self,
        bar: crate::bar_layout::BarSnapshot,
    ) -> Vec<(String, [f32; 4])> {
        let size = ((bar.display.frame.size.width as f32).max(1.0), bar.height);
        let ((w, h), scale, _) = normalize_frame_size(size, 1.0);
        self.with_runtime(
            (w, h),
            scale,
            true,
            false,
            Box::new(move |cx| bar.render(cx)),
            |rt| {
                rt.elements()
                    .iter()
                    .filter_map(|elem| {
                        let key = elem.key.as_deref()?;
                        crate::bar_layout::parse_bar_widget_key(key)?;
                        Some((key.to_owned(), elem.rect))
                    })
                    .collect()
            },
        )
    }

    pub(crate) fn measure_surface_size(
        &mut self,
        runtime: crate::driver::SlotRuntime,
        surface: &str,
        tokens: ThemeTokens,
        artwork_url: Option<&str>,
        max_size: (f32, f32),
    ) -> Option<(f32, f32)> {
        let bound_w = max_size.0.clamp(120.0, 1440.0);
        let bound_h = max_size.1.clamp(60.0, 1080.0);
        let surface_name = surface.to_owned();
        let symbols = self.symbols.clone();
        let artwork_cache = self.artwork_cache.clone();
        let icon_cache = self.icon_cache.clone();
        let artwork_url = artwork_url.map(str::to_owned);
        self.with_runtime(
            (bound_w, bound_h),
            1.0,
            true,
            false,
            Box::new(move |_cx| {
                let child = runtime.render_surface_el(
                    &surface_name,
                    &tokens,
                    RenderCtx {
                        sink: None,
                        symbols: symbols.as_ref(),
                        artwork_cache: artwork_cache.as_ref(),
                        artwork_url: artwork_url.as_deref(),
                        icon_cache: icon_cache.as_ref(),
                        hovered_marquees: None,
                        panel_open: false,
                    },
                );
                row().w_full().h_full().child(col().child(child))
            }),
            |rt| {
                let elements = rt.elements();
                let root = elements.get(2)?;
                let mut max_r = root.rect[0] + root.rect[2];
                let mut max_b = root.rect[1] + root.rect[3];
                for elem in elements.iter().skip(3) {
                    let [vx, vy, vw, vh] = elem.visible;
                    if !vx.is_finite()
                        || !vy.is_finite()
                        || !vw.is_finite()
                        || !vh.is_finite()
                        || vw <= 0.0
                        || vh <= 0.0
                    {
                        continue;
                    }
                    let r = vx + vw;
                    let b = vy + vh;
                    if r > max_r {
                        max_r = r;
                    }
                    if b > max_b {
                        max_b = b;
                    }
                }
                let w = max_r.ceil().clamp(120.0, bound_w);
                let h = max_b.ceil().clamp(60.0, bound_h);
                Some((w, h))
            },
        )
    }
}

pub(super) fn surface_root(
    snapshot: &SurfaceSnapshot,
    sink: Option<crate::ui_lower::UiEventSink>,
    symbols: Option<&SymbolResolver>,
    artwork_cache: Option<&Rc<RefCell<ArtworkCache>>>,
    icon_cache: Option<&Rc<RefCell<IconCache>>>,
    hovered_marquees: Option<&Rc<RefCell<std::collections::BTreeSet<String>>>>,
) -> El {
    col()
        .w_full()
        .h_full()
        .child(snapshot.runtime.render_surface_el(
            &snapshot.surface,
            &snapshot.tokens,
            RenderCtx {
                sink,
                symbols,
                artwork_cache,
                artwork_url: snapshot.artwork_url.as_deref(),
                icon_cache,
                hovered_marquees,
                panel_open: false,
            },
        ))
}

fn new_cached_runtime(logical_size: (f32, f32), scale: f32, dark: bool) -> CachedRuntime {
    let mut rt = Runtime::new(
        CachedHeadlessState { builder: None },
        cached_headless_view,
        logical_size,
        Env::new(dark, scale),
    );
    rt.transparent = true;
    CachedRuntime {
        rt,
        text_attached: false,
    }
}

fn drive_runtime<R>(
    entry: &mut CachedRuntime,
    logical_size: (f32, f32),
    scale: f32,
    dark: bool,
    need_text_atlas: bool,
    builder: HeadlessViewBuilder,
    f: impl FnOnce(&mut Runtime<CachedHeadlessState>) -> R,
) -> R {
    if need_text_atlas && !entry.text_attached {
        attach_text(&mut entry.rt.text.atlas);
        entry.text_attached = true;
    }
    entry.rt.set_viewport(logical_size, scale);
    entry.rt.set_system_dark(dark);
    entry.rt.state.builder = Some(builder);
    entry.rt.settle_all();
    if need_text_atlas {
        let _ = entry.rt.frame(0.0);
    } else {
        let _ = entry.rt.step_headless(0.0);
        let _ = entry.rt.step_headless(0.0);
    }
    let out = f(&mut entry.rt);
    // Drop captured state immediately so no `SlotRuntime` or `BarSnapshot` is retained.
    entry.rt.state.builder = None;
    out
}

fn collect_frame<S: 'static>(
    rt: &mut Runtime<S>,
    logical_size: (f32, f32),
    pixel_size: (u32, u32),
    scale: f32,
    render_png: bool,
    collect_elements: bool,
) -> Result<HeadlessFrame, String> {
    let element_count = rt.elements().len();
    let elements: Vec<HeadlessElement> = if collect_elements {
        rt.elements()
            .iter()
            .map(HeadlessElement::from_rune)
            .collect()
    } else {
        Vec::new()
    };
    let overflow_warnings: Vec<String> = rt
        .overflow_warnings()
        .into_iter()
        .map(|w| w.message)
        .collect();
    let png = if render_png {
        Some(rasterize_runtime_png(rt, pixel_size)?)
    } else {
        None
    };
    Ok(HeadlessFrame {
        logical_size,
        pixel_size,
        scale,
        element_count,
        elements,
        overflow_warnings,
        png,
    })
}

fn render_headless_inner<S: 'static>(
    state: S,
    view: fn(&S, &mut Cx<S>) -> El,
    logical_size: (f32, f32),
    opts: FrameOptions,
) -> Result<HeadlessFrame, String> {
    let ((w, h), scale, pixel_size) = normalize_frame_size(logical_size, opts.scale);

    let mut rt = Runtime::new(state, view, (w, h), Env::new(opts.dark, scale));
    rt.transparent = true;
    if opts.render_png {
        attach_text(&mut rt.text.atlas);
    }
    let _ = rt.frame(0.0);

    collect_frame(
        &mut rt,
        (w, h),
        pixel_size,
        scale,
        opts.render_png,
        opts.collect_elements,
    )
}

/// Renders one Rune view headlessly, returning the laid-out element tree, overflow warnings, and
/// optionally a CPU-rasterized sRGB PNG buffer.
pub fn render_headless<S: 'static>(
    state: S,
    view: fn(&S, &mut Cx<S>) -> El,
    logical_size: (f32, f32),
    scale: f32,
    dark: bool,
    render_png: bool,
) -> Result<HeadlessFrame, String> {
    render_headless_inner(
        state,
        view,
        logical_size,
        FrameOptions {
            scale,
            dark,
            render_png,
            collect_elements: true,
        },
    )
}

fn rasterize_runtime_png<S: 'static>(
    rt: &mut Runtime<S>,
    (wp, hp): (u32, u32),
) -> Result<Vec<u8>, String> {
    let byte_len = (wp as usize)
        .checked_mul(hp as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| format!("headless target {wp}x{hp} overflows buffer size"))?;

    let mut painter = CpuPainter::new(1);
    if rt.text.atlas.has_pending_fills() {
        let _ = painter.fill_masks(&mut rt.text.atlas);
    }

    let core = rt.core();
    let scene = Scene::new(
        &core.instances,
        &core.text.atlas,
        &core.images,
        (wp, hp),
        [0.0, 0.0, 0.0, 0.0],
    )
    .lcd(false)
    .srgb_blend(core.srgb_blend())
    .fade_stops(core.fade_stops())
    .backdrop_filters(core.backdrop_filters())
    .effect_backdrops(core.effect_backdrops())
    .font_smoothing(core.font_smoothing());

    let mut pixels = vec![0u8; byte_len];
    let mut target = Target::new(&mut pixels, wp, hp);
    match painter.paint(&scene, &mut target) {
        Ok(_) => {}
        Err(why) if why.is_degradable() => {
            let degraded = scene.degraded(true);
            painter
                .paint(&degraded, &mut target)
                .map_err(|hard| format!("CPU headless rasterizer requires GPU: {hard:?}"))?;
        }
        Err(hard) => {
            return Err(format!("CPU headless rasterizer requires GPU: {hard:?}"));
        }
    }

    bgra_premul_to_straight_rgba_in_place(&mut pixels);
    encode_png_rgba8(wp, hp, &pixels).map_err(|e| format!("PNG encode failed: {e}"))
}

fn bgra_premul_to_straight_rgba_in_place(pixels: &mut [u8]) {
    for px in pixels.as_chunks_mut::<4>().0 {
        let [b, g, r, a] = *px;
        *px = if a == 0 {
            [0, 0, 0, 0]
        } else if a == 255 {
            [r, g, b, 255]
        } else {
            let a32 = u32::from(a);
            let half = a32 / 2;
            let unpremul = |c: u8| -> u8 { ((u32::from(c) * 255 + half) / a32).min(255) as u8 };
            [unpremul(r), unpremul(g), unpremul(b), a]
        };
    }
}

/// Converts premultiplied sRGB BGRA8 pixels from `CpuPainter` to straight sRGB RGBA8.
#[must_use]
pub fn bgra_premul_to_straight_rgba(bgra: &[u8]) -> Vec<u8> {
    let mut rgba = bgra.to_vec();
    bgra_premul_to_straight_rgba_in_place(&mut rgba);
    rgba
}

fn linear_channel_to_srgb_u8(c: f32) -> u8 {
    let c = if c.is_finite() {
        c.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let s = if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Formats a linear-sRGB Rune [`Color`] as `#rrggbb` (opaque) or `#rrggbbaa`.
#[must_use]
pub fn linear_color_to_hex(color: Color) -> String {
    let r = linear_channel_to_srgb_u8(color.r);
    let g = linear_channel_to_srgb_u8(color.g);
    let b = linear_channel_to_srgb_u8(color.b);
    let a = if color.a.is_finite() {
        (color.a.clamp(0.0, 1.0) * 255.0).round() as u8
    } else {
        255
    };
    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    #[tear_pbt::test]
    fn normalize_frame_size_produces_finite_positive_dimensions_for_hostile_floats() {
        let hostile = gens::constant_from([
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -10_000.0,
            -1.0,
            -0.0,
            0.0,
            0.25,
            1.0,
            2.0,
            4.0,
            8.0,
            320.0,
            1512.0,
            1e6,
        ]);
        let g = gens::tuple((hostile.clone(), hostile.clone(), hostile));
        property(g, |_cx, (w, h, scale)| {
            let ((nw, nh), nscale, (wp, hp)) = normalize_frame_size((w, h), scale);
            prop_assert!(nw.is_finite() && nw >= 1.0);
            prop_assert!(nh.is_finite() && nh >= 1.0);
            prop_assert!(nscale.is_finite() && (1.0..=4.0).contains(&nscale));
            prop_assert!(wp >= 1 && hp >= 1);
            if w.is_finite() && w >= 1.0 {
                prop_assert_eq!(nw, w);
            }
            if h.is_finite() && h >= 1.0 {
                prop_assert_eq!(nh, h);
            }
            if scale.is_finite() {
                prop_assert_eq!(nscale, scale.clamp(1.0, 4.0));
            } else {
                prop_assert_eq!(nscale, 2.0);
            }
        })
        .check();
    }
}
