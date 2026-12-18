//! Native headless Rune layout inspection and CPU PNG rasterization.
//!
//! Runs Rune's real layout, text shaping, and `CpuPainter` rasterizer in-process with zero GPU
//! setup, zero WindowServer, and zero Screen Recording permission. Shared by `gary tree`,
//! `gary capture`, `gary plugin check`, and headless layout regression tests.

use rune::render::cpu_boot::{CpuPainter, Scene, Target, attach_text};
use rune::{Color, Cx, El, ElementInfo, Env, Runtime, encode_png_rgba8};

/// Resolved typography for a rendered text element.
#[derive(Debug, Clone, PartialEq)]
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
        let mut obj = serde_json::Map::new();
        obj.insert("path".to_owned(), serde_json::json!(self.path));
        obj.insert("role".to_owned(), serde_json::json!(self.role));
        obj.insert("rect".to_owned(), serde_json::json!(self.rect));
        if self.visible != self.rect {
            obj.insert("visible".to_owned(), serde_json::json!(self.visible));
        }
        if let Some(ref key) = self.key {
            obj.insert("key".to_owned(), serde_json::json!(key));
        }
        if let Some(ref test_id) = self.test_id {
            obj.insert("testId".to_owned(), serde_json::json!(test_id));
        }
        if let Some(ref label) = self.label {
            obj.insert("label".to_owned(), serde_json::json!(label));
        }
        if let Some(ref text) = self.text {
            obj.insert("text".to_owned(), serde_json::json!(text));
        }
        if let Some(parent) = self.parent {
            obj.insert("parent".to_owned(), serde_json::json!(parent));
        }
        if (self.opacity - 1.0).abs() > 1e-3 {
            obj.insert("opacity".to_owned(), serde_json::json!(self.opacity));
        }
        if let Some(ref fill) = self.fill {
            obj.insert("fill".to_owned(), serde_json::json!(fill));
        }
        if let Some(ref text_color) = self.text_color {
            obj.insert("textColor".to_owned(), serde_json::json!(text_color));
        }
        if let Some(ref font) = self.font {
            obj.insert(
                "font".to_owned(),
                serde_json::json!({
                    "family": font.family,
                    "size": font.size,
                    "weight": font.weight,
                    "lineHeight": font.line_height,
                    "italic": font.italic,
                }),
            );
        }
        if self.text_cut {
            obj.insert("textCut".to_owned(), serde_json::json!(true));
        }
        if self.clips {
            obj.insert("clips".to_owned(), serde_json::json!(true));
        }
        if self.disabled {
            obj.insert("disabled".to_owned(), serde_json::json!(true));
        }
        if self.focused {
            obj.insert("focused".to_owned(), serde_json::json!(true));
        }
        serde_json::Value::Object(obj)
    }
}

/// Output of one headless Rune layout + optional CPU PNG render pass.
#[derive(Debug, Clone)]
pub struct HeadlessFrame {
    pub logical_size: (f32, f32),
    pub pixel_size: (u32, u32),
    pub scale: f32,
    pub elements: Vec<HeadlessElement>,
    pub overflow_warnings: Vec<String>,
    pub png: Option<Vec<u8>>,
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

    let mut rt = Runtime::new(state, view, (w, h), Env::new(dark, scale));
    rt.transparent = true;
    if render_png {
        attach_text(&mut rt.text.atlas);
    }
    let _ = rt.frame(0.0);

    let elements: Vec<HeadlessElement> = rt
        .elements()
        .iter()
        .map(HeadlessElement::from_rune)
        .collect();
    let overflow_warnings: Vec<String> = rt
        .overflow_warnings()
        .into_iter()
        .map(|w| w.message)
        .collect();

    let png = if render_png {
        Some(rasterize_runtime_png(&mut rt, (wp, hp))?)
    } else {
        None
    };

    Ok(HeadlessFrame {
        logical_size: (w, h),
        pixel_size: (wp, hp),
        scale,
        elements,
        overflow_warnings,
        png,
    })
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

    let mut bgra = vec![0u8; byte_len];
    let mut target = Target::new(&mut bgra, wp, hp);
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

    let rgba = bgra_premul_to_straight_rgba(&bgra);
    encode_png_rgba8(wp, hp, &rgba).map_err(|e| format!("PNG encode failed: {e}"))
}

/// Converts premultiplied sRGB BGRA8 pixels from `CpuPainter` to straight sRGB RGBA8.
#[must_use]
pub fn bgra_premul_to_straight_rgba(bgra: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(bgra.len());
    for px in bgra.as_chunks::<4>().0 {
        let b = px[0];
        let g = px[1];
        let r = px[2];
        let a = px[3];
        if a == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            rgba.extend_from_slice(&[r, g, b, 255]);
        } else {
            let a32 = u32::from(a);
            let half = a32 / 2;
            let unpremul = |c: u8| -> u8 { ((u32::from(c) * 255 + half) / a32).min(255) as u8 };
            rgba.extend_from_slice(&[unpremul(r), unpremul(g), unpremul(b), a]);
        }
    }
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
