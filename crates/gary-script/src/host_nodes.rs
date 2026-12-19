//! Custom Rune `HostNode`s (`<sf-symbol>`, `<material>`, `<divider>`, `<kbd>`) and elevation
//! shadow presets exposed to plugin TSX rendering.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};

use gary_types::Rgba;
use rune::{
    Color, Easing, Image, ImageCache, LoopSpec, Shadow, SurfaceFit, SystemMaterial, TextStyle, el,
    row, text,
};
use rune_psychoscript::{HostNode, Shadows};

/// Platform-provided rasterizer/cache for SF Symbols (supplied by `gary-macos` in production,
/// or a mock/stub in cross-platform headless tests).
pub trait SymbolProvider: Send + Sync + 'static {
    fn resolve(&self, name: &str, size: f32) -> Option<Image>;
}

fn rgba_to_color(c: Rgba) -> Color {
    Color::srgba_u8(
        (c.r().clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.g().clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.b().clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.a().clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

fn parse_color(raw: Option<&str>, fallback: Color) -> Color {
    raw.and_then(|s| Rgba::parse_hex(s).ok())
        .map_or(fallback, rgba_to_color)
}

fn drop_shadow(x: f32, y: f32, blur: f32, spread: f32, alpha: f32) -> Shadow {
    Shadow {
        x,
        y,
        blur,
        spread,
        color: Color::srgba_u8(0, 0, 0, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8),
        inset: false,
    }
}

fn inset_highlight(y: f32, blur: f32, light: bool, alpha: f32) -> Shadow {
    let ch = if light { 255 } else { 0 };
    Shadow {
        x: 0.0,
        y,
        blur,
        spread: 0.0,
        color: Color::srgba_u8(ch, ch, ch, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8),
        inset: true,
    }
}

fn shadow_for(name: &str, dark: bool) -> Option<Vec<Shadow>> {
    let scale = if dark { 1.0 } else { 0.42 };
    let hi = if dark { 0.09 } else { 0.45 };
    match name {
        "glass" => Some(vec![
            drop_shadow(0.0, 14.0, 34.0, -4.0, 0.52 * scale),
            drop_shadow(0.0, 2.0, 8.0, 0.0, 0.28 * scale),
            inset_highlight(1.0, 0.0, true, hi),
        ]),
        "popover" => Some(vec![
            drop_shadow(0.0, 10.0, 28.0, -4.0, 0.46 * scale),
            drop_shadow(0.0, 2.0, 6.0, 0.0, 0.24 * scale),
            inset_highlight(1.0, 0.0, true, hi * 0.9),
        ]),
        "osd" => Some(vec![
            drop_shadow(0.0, 10.0, 26.0, -4.0, 0.44 * scale),
            drop_shadow(0.0, 2.0, 6.0, 0.0, 0.22 * scale),
            inset_highlight(1.0, 0.0, true, hi),
        ]),
        "card" => Some(vec![
            drop_shadow(0.0, 6.0, 18.0, -2.0, 0.34 * scale),
            drop_shadow(0.0, 1.0, 3.0, 0.0, 0.20 * scale),
            inset_highlight(1.0, 0.0, true, hi * 0.8),
        ]),
        "control" => Some(vec![
            drop_shadow(0.0, 1.0, 3.0, 0.0, 0.28 * scale),
            inset_highlight(1.0, 0.0, true, hi * 0.9),
        ]),
        "thumb" => Some(vec![
            drop_shadow(0.0, 1.5, 4.0, 0.0, 0.42 * scale),
            drop_shadow(0.0, 0.5, 1.0, 0.0, 0.24 * scale),
        ]),
        "well" => Some(vec![inset_highlight(1.0, 2.0, false, 0.28 * scale)]),
        "kbd" => Some(vec![
            drop_shadow(0.0, 1.0, 0.5, 0.0, 0.32 * scale),
            inset_highlight(1.0, 0.0, true, hi),
        ]),
        "raised" => Some(vec![drop_shadow(0.0, 2.0, 6.0, 0.0, 0.24 * scale)]),
        _ => None,
    }
}

fn build_shadow_presets() -> BTreeMap<&'static str, [Vec<Shadow>; 2]> {
    const NAMES: [&str; 9] = [
        "glass", "popover", "osd", "card", "control", "thumb", "well", "kbd", "raised",
    ];
    let mut table = BTreeMap::new();
    for name in NAMES {
        let light = shadow_for(name, false).unwrap_or_default();
        let dark = shadow_for(name, true).unwrap_or_default();
        table.insert(name, [light, dark]);
    }
    table
}

/// Elevation shadow tokens exposed via JSX `shadow="glass" | "popover" | "card" | "osd" |
/// "control" | "thumb" | "well" | "kbd" | "raised"`.
#[must_use]
pub fn build_shadows() -> Shadows {
    Rc::new(|name: &str, dark: bool| {
        static PRESETS: OnceLock<BTreeMap<&'static str, [Vec<Shadow>; 2]>> = OnceLock::new();
        let table = PRESETS.get_or_init(build_shadow_presets);
        table.get(name).map(|pair| pair[usize::from(dark)].clone())
    })
}

fn parse_chart_values(raw: &str) -> Vec<f64> {
    raw.split(',')
        .filter_map(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .collect()
}

fn eval_monotone_hermite(ys: &[f64], t_norm: f64) -> (f64, f64) {
    let n = ys.len();
    if n == 0 {
        return (0.5, 0.0);
    }
    if n == 1 {
        return (ys[0], 0.0);
    }
    let scaled = t_norm.clamp(0.0, 1.0) * (n - 1) as f64;
    let i = (scaled.floor() as usize).min(n - 2);
    let u = scaled - i as f64;

    // Secants d[k] = ys[k+1] - ys[k] on unit-spaced knots.
    let d = |k: usize| -> f64 { ys[k + 1] - ys[k] };
    let tangent = |k: usize| -> f64 {
        if k == 0 {
            d(0)
        } else if k == n - 1 {
            d(n - 2)
        } else {
            let dl = d(k - 1);
            let dr = d(k);
            if dl * dr <= 0.0 {
                0.0
            } else {
                2.0 * dl * dr / (dl + dr)
            }
        }
    };

    let y0 = ys[i];
    let y1 = ys[i + 1];
    let mut m0 = tangent(i);
    let mut m1 = tangent(i + 1);
    let dk = y1 - y0;
    if dk.abs() < 1e-9 {
        m0 = 0.0;
        m1 = 0.0;
    } else {
        let a = m0 / dk;
        let b = m1 / dk;
        let h2 = a * a + b * b;
        if h2 > 9.0 {
            let tau = 3.0 / h2.sqrt();
            m0 = tau * a * dk;
            m1 = tau * b * dk;
        }
    }

    let u2 = u * u;
    let u3 = u2 * u;
    let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
    let h10 = u3 - 2.0 * u2 + u;
    let h01 = -2.0 * u3 + 3.0 * u2;
    let h11 = u3 - u2;
    let val = h00 * y0 + h10 * m0 + h01 * y1 + h11 * m1;

    let dh00 = 6.0 * u2 - 6.0 * u;
    let dh10 = 3.0 * u2 - 4.0 * u + 1.0;
    let dh01 = -6.0 * u2 + 6.0 * u;
    let dh11 = 3.0 * u2 - 2.0 * u;
    let deriv_per_seg = dh00 * y0 + dh10 * m0 + dh01 * y1 + dh11 * m1;
    (val, deriv_per_seg * (n - 1) as f64)
}

fn rasterize_chart_rgba(
    values: &[f64],
    width_pt: f32,
    height_pt: f32,
    stroke_pt: f32,
    color: Rgba,
    fill_alpha: f32,
) -> (u32, u32, Vec<u8>) {
    let scale = 2.0f64;
    let w = ((f64::from(width_pt) * scale).round() as u32).clamp(4, 2048);
    let h = ((f64::from(height_pt) * scale).round() as u32).clamp(4, 1024);
    let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
    if values.len() < 2 {
        return (w, h, buf);
    }

    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for &v in values {
        if v < min_v {
            min_v = v;
        }
        if v > max_v {
            max_v = v;
        }
    }
    let span = (max_v - min_v).max(1.0);
    let pad_y = (f64::from(stroke_pt) * scale * 2.5).min(f64::from(h) * 0.22);
    let pad_x = (f64::from(stroke_pt) * scale * 1.5).min(f64::from(w) * 0.08);
    let usable_w = (f64::from(w) - 2.0 * pad_x).max(1.0);
    let usable_h = (f64::from(h) - 2.0 * pad_y).max(1.0);

    let norm_ys: Vec<f64> = values
        .iter()
        .map(|&v| pad_y + (1.0 - (v - min_v) / span) * usable_h)
        .collect();

    let half_stroke = f64::from(stroke_pt.clamp(0.75, 6.0)) * scale * 0.5;
    let aa = 1.15f64;
    let r = (color.r().clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (color.g().clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (color.b().clamp(0.0, 1.0) * 255.0).round() as u8;
    let base_a = color.a().clamp(0.0, 1.0);
    let max_fill = f64::from(fill_alpha.clamp(0.0, 0.45)) * base_a;

    for px in 0..w {
        let fx = f64::from(px) + 0.5;
        if fx < pad_x - half_stroke - aa || fx > f64::from(w) - pad_x + half_stroke + aa {
            continue;
        }
        let t = ((fx - pad_x) / usable_w).clamp(0.0, 1.0);
        let (cy, dy_dt) = eval_monotone_hermite(&norm_ys, t);
        let slope = dy_dt / usable_w;
        let inv_norm = 1.0 / (1.0 + slope * slope).sqrt();
        let end_fade = if fx < pad_x {
            (1.0 - (pad_x - fx) / (half_stroke + aa)).clamp(0.0, 1.0)
        } else if fx > f64::from(w) - pad_x {
            (1.0 - (fx - (f64::from(w) - pad_x)) / (half_stroke + aa)).clamp(0.0, 1.0)
        } else {
            1.0
        };

        for py in 0..h {
            let fy = f64::from(py) + 0.5;
            let dist = (fy - cy).abs() * inv_norm;
            let stroke_a = if dist <= half_stroke - aa * 0.5 {
                base_a * end_fade
            } else if dist < half_stroke + aa * 0.5 {
                let k = 1.0 - (dist - (half_stroke - aa * 0.5)) / aa;
                base_a * end_fade * k * k * (3.0 - 2.0 * k)
            } else {
                0.0
            };

            let fill_a = if max_fill > 0.0 && fy > cy && fx >= pad_x && fx <= f64::from(w) - pad_x {
                let frac = ((fy - cy) / (f64::from(h) - cy).max(1.0)).clamp(0.0, 1.0);
                max_fill * (1.0 - frac).powf(1.6)
            } else {
                0.0
            };

            let a = stroke_a.max(fill_a);
            if a <= 0.002 {
                continue;
            }
            let idx = ((py as usize) * (w as usize) + (px as usize)) * 4;
            buf[idx] = r;
            buf[idx + 1] = g;
            buf[idx + 2] = b;
            buf[idx + 3] = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    (w, h, buf)
}
static CHART_IMAGE_CACHE: OnceLock<ImageCache> = OnceLock::new();
static CHART_MEMO: OnceLock<Mutex<BTreeMap<u64, Image>>> = OnceLock::new();
static MEDIA_IMAGE_CACHE: OnceLock<ImageCache> = OnceLock::new();
static MEDIA_IMAGE_MEMO: OnceLock<Mutex<BTreeMap<u64, Image>>> = OnceLock::new();

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b if b.is_ascii_whitespace() => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

fn hash_chart_key(raw: &str, w: f32, h: f32, stroke: f32, fill_alpha: f32, color_str: &str) -> u64 {
    fn mix(mut hash: u64, bytes: &[u8]) -> u64 {
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    hash = mix(hash, raw.as_bytes());
    hash = mix(hash, &w.to_bits().to_le_bytes());
    hash = mix(hash, &h.to_bits().to_le_bytes());
    hash = mix(hash, &stroke.to_bits().to_le_bytes());
    hash = mix(hash, &fill_alpha.to_bits().to_le_bytes());
    mix(hash, color_str.as_bytes())
}

/// Builds Gary's standard custom `HostNode`s for plugin TSX rendering.
#[must_use]
pub fn build_host_nodes(symbols: Option<Arc<dyn SymbolProvider>>) -> Vec<HostNode> {
    let sf_symbol = HostNode::new("sf-symbol", move |args| {
        let name = args.string("name").unwrap_or("questionmark.circle");
        let size = args.number("size").unwrap_or(14.0).clamp(4.0, 256.0) as f32;
        let tint = parse_color(args.string("color"), Color::WHITE);
        if let Some(ref provider) = symbols
            && let Some(img) = provider.resolve(name, size)
        {
            return Ok(el()
                .size(size, size)
                .pixels_fit(img.pixels(), SurfaceFit::Fit)
                .pixels_tint(tint));
        }
        Ok(el().size(size, size))
    });

    let material = HostNode::new("material", |args| {
        let kind = match args.string("kind").unwrap_or("glass") {
            "sidebar" => SystemMaterial::Sidebar,
            "popover" => SystemMaterial::Popover,
            "blur" | "backdrop" => SystemMaterial::Backdrop,
            _ => SystemMaterial::Glass,
        };
        let mut node = el().system_material(kind);
        if let Some(radius) = args.number("radius") {
            let r = radius.max(0.0) as f32;
            node = node.radius(r).clip_rounded(r);
        }
        if !args.children.is_empty() {
            node = node.children(std::mem::take(&mut args.children));
        }
        Ok(node)
    });

    let divider = HostNode::new("divider", |args| {
        let vertical = args.flag("vertical");
        let thickness = args.number("thickness").unwrap_or(1.0).clamp(0.5, 16.0) as f32;
        let mut node = if vertical {
            el().w(thickness).h_full()
        } else {
            el().w_full().h(thickness)
        };
        if let Some(raw) = args.string("color")
            && let Ok(c) = Rgba::parse_hex(raw)
        {
            node = node.fill(rgba_to_color(c));
        }
        Ok(node)
    });

    let kbd = HostNode::new("kbd", |args| {
        let label = args.string("text").or_else(|| args.content()).unwrap_or("");
        let bg = parse_color(args.string("fill"), Color::srgba_u8(255, 255, 255, 16));
        let border = parse_color(args.string("border"), Color::srgba_u8(255, 255, 255, 36));
        let fg = parse_color(args.string("color"), Color::srgba_u8(230, 232, 236, 210));
        let size = args.number("size").unwrap_or(10.0).clamp(8.0, 16.0) as f32;
        Ok(el()
            .px(5.0)
            .py(1.5)
            .min_w(18.0)
            .radius(5.0)
            .fill(bg)
            .border(1.0, border)
            .center()
            .box_shadow(drop_shadow(0.0, 1.0, 0.5, 0.0, 0.28))
            .box_shadow(inset_highlight(1.0, 0.0, true, 0.09))
            .child(
                text(label)
                    .font(TextStyle::new(size, 500.0))
                    .color(fg)
                    .nowrap(),
            ))
    });

    let hidden = HostNode::new("hidden", |_args| Ok(el().absolute(0.0, 0.0).size(0.0, 0.0)));

    let chart = HostNode::new("chart", |args| {
        let raw = args.string("values").unwrap_or("");
        let w = args.number("w").unwrap_or(268.0).clamp(16.0, 1024.0) as f32;
        let h = args.number("h").unwrap_or(68.0).clamp(16.0, 512.0) as f32;
        let stroke = args.number("stroke").unwrap_or(2.0).clamp(0.75, 6.0) as f32;
        let fill_alpha = args.number("fillAlpha").unwrap_or(0.10).clamp(0.0, 0.45) as f32;
        let color_str = args.string("color").unwrap_or("#d4d8dc");

        let key = hash_chart_key(raw, w, h, stroke, fill_alpha, color_str);
        let memo = CHART_MEMO.get_or_init(|| Mutex::new(BTreeMap::new()));
        let cached = memo.lock().ok().and_then(|guard| guard.get(&key).cloned());
        let img = if let Some(img) = cached {
            img
        } else {
            let values = parse_chart_values(raw);
            if values.len() < 2 {
                return Ok(el().w(w).h(h));
            }
            let color = Rgba::parse_hex(color_str).unwrap_or(Rgba::from_u8(212, 216, 220, 255));
            let (pw, ph, rgba) = rasterize_chart_rgba(&values, w, h, stroke, color, fill_alpha);
            let cache = CHART_IMAGE_CACHE.get_or_init(|| ImageCache::new(Arc::new(|| {})));
            let created = cache.rgba(pw, ph, rgba);
            if let Ok(mut guard) = memo.lock() {
                if guard.len() >= 64 {
                    guard.clear();
                }
                guard.insert(key, created.clone());
            }
            created
        };

        Ok(el().size(w, h).pixels_fit(img.pixels(), SurfaceFit::Fill))
    });

    let image = HostNode::new("image", |args| {
        let src = args
            .string("src")
            .or_else(|| args.string("path"))
            .unwrap_or("");
        let w = args
            .number("w")
            .or_else(|| args.number("width"))
            .unwrap_or(56.0)
            .clamp(1.0, 2048.0) as f32;
        let h = args
            .number("h")
            .or_else(|| args.number("height"))
            .unwrap_or(56.0)
            .clamp(1.0, 2048.0) as f32;
        let radius = args.number("radius").map(|r| r.max(0.0) as f32);
        let fit = match args.string("fit").unwrap_or("fill") {
            "fit" | "contain" => SurfaceFit::Fit,
            _ => SurfaceFit::Fill,
        };

        let mut node = el().size(w, h);
        if let Some(r) = radius {
            node = node.radius(r).clip_rounded(r);
        }
        if src.is_empty() {
            return Ok(node);
        }

        let key = hash_bytes(src.as_bytes());
        let memo = MEDIA_IMAGE_MEMO.get_or_init(|| Mutex::new(BTreeMap::new()));
        let cached = memo.lock().ok().and_then(|g| g.get(&key).cloned());
        let img = if let Some(img) = cached {
            Some(img)
        } else {
            let cache = MEDIA_IMAGE_CACHE.get_or_init(|| ImageCache::new(Arc::new(|| {})));
            let loaded = if let Some(rest) = src.strip_prefix("data:") {
                rest.split_once(";base64,")
                    .and_then(|(_, b64)| decode_base64(b64))
                    .map(|bytes| cache.load(bytes))
            } else {
                Some(cache.file(src, w.max(h), 2.0))
            };
            if let Some(ref created) = loaded
                && let Ok(mut g) = memo.lock()
            {
                if g.len() >= 32 {
                    g.clear();
                }
                g.insert(key, created.clone());
            }
            loaded
        };

        if let Some(img) = img {
            node = node.pixels_fit(img.pixels(), fit);
        }
        Ok(node)
    });

    let marquee = HostNode::new("marquee", |args| {
        let content = args.string("text").or_else(|| args.content()).unwrap_or("");
        let w = args
            .number("w")
            .or_else(|| args.number("width"))
            .unwrap_or(200.0)
            .clamp(16.0, 2048.0) as f32;
        let size = args.number("size").unwrap_or(13.0).clamp(8.0, 64.0) as f32;
        let weight = match args.string("weight").unwrap_or("regular") {
            "light" => 300.0,
            "medium" => 500.0,
            "semibold" => 600.0,
            "bold" => 700.0,
            _ => 400.0,
        };
        let fg = parse_color(args.string("color"), Color::WHITE);
        let active = args.flag("active");
        let gap = args.number("gap").unwrap_or(36.0).clamp(8.0, 128.0) as f32;
        let speed = args.number("speed").unwrap_or(44.0).clamp(12.0, 200.0);

        Ok(build_marquee_el(
            content, w, size, weight, fg, active, gap, speed,
        ))
    });

    vec![
        sf_symbol, material, divider, kbd, hidden, chart, image, marquee,
    ]
}

#[allow(clippy::too_many_arguments)]
fn build_marquee_el(
    content: &str,
    w: f32,
    size: f32,
    weight: f32,
    fg: Color,
    active: bool,
    gap: f32,
    speed: f64,
) -> rune::El {
    let make_text = |s: &str| {
        text(s)
            .font(TextStyle::new(size, weight))
            .color(fg)
            .nowrap()
    };

    if !active || content.is_empty() {
        return row()
            .key("marquee.viewport")
            .w(w)
            .clip_x()
            .child(make_text(content).max_w(w).truncate_fade());
    }

    // Approximate period in seconds from string length so visual speed feels steady;
    // the 3-copy track with shrink_by(0.0) has exact width 3 * (text_w + gap), so a linear
    // slide from 0 to -1/3 translates by exactly one copy+gap per period with a 0px wrap seam.
    let est_px = (content.chars().count() as f64) * f64::from(size) * 0.62 + f64::from(gap);
    let period = (est_px / speed).clamp(1.5, 30.0);

    let copy = |k: &'static str| {
        row()
            .key(k)
            .pr(gap)
            .shrink_by(0.0)
            .child(make_text(content).shrink_by(0.0))
    };

    let track = row()
        .key("marquee.track")
        .shrink_by(0.0)
        .child(copy("marquee.c0"))
        .child(copy("marquee.c1"))
        .child(copy("marquee.c2"))
        .looping(LoopSpec::slide(period, [0.0, 0.0], [-1.0 / 3.0, 0.0]).easing(Easing::LINEAR));

    row().key("marquee.viewport").w(w).clip_x().child(track)
}

#[cfg(test)]
mod marquee_tests {
    use super::*;
    use rune::{Env, Runtime};

    fn view_marquee(
        state: &(&'static str, bool),
        _: &mut rune::Cx<(&'static str, bool)>,
    ) -> rune::El {
        el().child(build_marquee_el(
            state.0,
            206.0,
            12.0,
            400.0,
            Color::WHITE,
            state.1,
            36.0,
            44.0,
        ))
    }

    fn run_marquee(text: &'static str, active: bool) -> Runtime<(&'static str, bool)> {
        Runtime::new(
            (text, active),
            view_marquee,
            (304.0, 120.0),
            Env::new(true, 2.0),
        )
    }

    #[test]
    fn three_copy_track_is_unshrunk_linear_and_seamless() {
        let label = "Villager · GOOD GOD, MR. VILLAGER (Extended Edition)";
        let mut rt = run_marquee(label, true);
        rt.frame(0.0);

        let vp = rt.presented("marquee.viewport").expect("viewport").0;
        let track0 = rt.presented("marquee.track").expect("track at t=0").0;
        let c0 = rt.presented("marquee.c0").expect("c0").0;
        let c1 = rt.presented("marquee.c1").expect("c1").0;
        let c2 = rt.presented("marquee.c2").expect("c2").0;

        assert!((vp[2] - 206.0).abs() < 0.5, "viewport width={}", vp[2]);
        assert!((c0[2] - c1[2]).abs() < 0.1, "c0={} c1={}", c0[2], c1[2]);
        assert!((c1[2] - c2[2]).abs() < 0.1, "c1={} c2={}", c1[2], c2[2]);
        assert!(
            track0[2] > vp[2] * 2.0,
            "track must not shrink to viewport: track={} vp={}",
            track0[2],
            vp[2]
        );
        assert!(
            (track0[2] - 3.0 * c0[2]).abs() < 0.5,
            "track={} expected 3*c0={}",
            track0[2],
            3.0 * c0[2]
        );

        let est_px = (label.chars().count() as f64) * 12.0 * 0.62 + 36.0;
        let period = (est_px / 44.0).clamp(1.5, 30.0);

        // Verify strictly linear motion (rt.frame takes delta time dt)
        rt.frame(period * 0.25);
        let x25 = rt.presented("marquee.track").expect("t=0.25").0[0];
        rt.frame(period * 0.25);
        let x50 = rt.presented("marquee.track").expect("t=0.50").0[0];
        rt.frame(period * 0.25);
        let x75 = rt.presented("marquee.track").expect("t=0.75").0[0];

        let dx1 = x25 - track0[0];
        let dx2 = x50 - x25;
        let dx3 = x75 - x50;
        let expected_quarter = -(c0[2] * 0.25);
        assert!(
            (dx1 - expected_quarter).abs() < 1.0
                && (dx2 - expected_quarter).abs() < 1.0
                && (dx3 - expected_quarter).abs() < 1.0,
            "motion must be linear: dx1={dx1} dx2={dx2} dx3={dx3} expected={expected_quarter}"
        );

        // Verify seamless wrap across period boundary (0.75 + 0.249 = 0.999, then +0.002 = 1.001)
        rt.frame(period * 0.249);
        let c1_before_wrap = rt.presented("marquee.c1").expect("c1 before wrap").0[0];
        rt.frame(period * 0.002);
        let c0_after_wrap = rt.presented("marquee.c0").expect("c0 after wrap").0[0];
        assert!(
            (c1_before_wrap - c0_after_wrap).abs() < 2.0,
            "wrap seam jump: c1_before={c1_before_wrap} c0_after={c0_after_wrap}"
        );
    }

    #[test]
    fn hover_toggle_preserves_height_and_handles_edge_cases() {
        let mut rt = run_marquee("Villager · GOOD GOD, MR. VILLAGER", false);
        rt.frame(0.0);
        let h_idle = rt.presented("marquee.viewport").expect("idle vp").0[3];

        rt.state.1 = true;
        rt.frame(0.1);
        let h_active = rt.presented("marquee.viewport").expect("active vp").0[3];
        assert!(
            (h_idle - h_active).abs() < 0.5,
            "height must not jump on hover: idle={h_idle} active={h_active}"
        );

        // Rapid hover out -> in -> out
        rt.state.1 = false;
        rt.frame(0.2);
        rt.state.1 = true;
        rt.frame(0.3);
        rt.state.1 = false;
        rt.frame(0.4);
        assert!(rt.presented("marquee.viewport").is_some());

        // Edge cases: empty, 1 char, unicode
        for sample in ["", "A", "🎵 東京 · Café — Super Long Title 1234567890"] {
            let mut edge = run_marquee(sample, true);
            edge.frame(0.0);
            edge.frame(1.0);
            assert!(edge.presented("marquee.viewport").is_some());
        }
    }
}
