//! Retina-crisp SVG frequency response curve rasterization for the Equalizer view.

use std::cell::RefCell;
use std::fmt::Write as _;

use gary_types::Equalizer;
use rune::{Color, El, Pixels, SurfaceFit, SvgRasterOptions, el, svg_rgba_with_options};

use crate::dsp_math::{
    AXIS_GAIN_SPAN_DB, PREVIEW_SAMPLE_RATE, freq_to_norm, gain_to_norm, sample_curve,
};

pub const CURVE_WIDTH: f32 = 592.0;
pub const CURVE_HEIGHT: f32 = 148.0;
const GRID_FREQS: [f64; 8] = [
    50.0, 100.0, 250.0, 500.0, 1_000.0, 2_000.0, 5_000.0, 10_000.0,
];
const GRID_DBS: [f64; 5] = [-12.0, -6.0, 0.0, 6.0, 12.0];
const CURVE_SAMPLES: usize = 96;

fn linear_to_srgb_u8(c: f32) -> u8 {
    let x = c.clamp(0.0, 1.0);
    let srgb = if x <= 0.003_130_8 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn color_hex(c: Color) -> String {
    format!(
        "#{:02x}{:02x}{:02x}",
        linear_to_srgb_u8(c.r),
        linear_to_srgb_u8(c.g),
        linear_to_srgb_u8(c.b)
    )
}

fn build_curve_svg(
    eq: Option<&Equalizer>,
    stroke_color: Color,
    grid_color: Color,
    zero_color: Color,
    bypassed: bool,
) -> Option<String> {
    let w = f64::from(CURVE_WIDTH);
    let h = f64::from(CURVE_HEIGHT);
    let stroke_hex = color_hex(stroke_color);
    let grid_hex = color_hex(grid_color);
    let zero_hex = color_hex(zero_color);
    let stroke_alpha = if bypassed { "0.35" } else { "0.95" };
    let fill_alpha = if bypassed { "0.06" } else { "0.22" };

    let mut body = String::with_capacity(2048);
    for &freq in &GRID_FREQS {
        let x = f64::from(freq_to_norm(freq)) * w;
        write!(
            body,
            "<line x1=\"{x:.1}\" y1=\"0\" x2=\"{x:.1}\" y2=\"{h:.1}\" stroke=\"{grid_hex}\" stroke-opacity=\"0.16\" stroke-width=\"1\"/>"
        )
        .ok()?;
    }
    for &db in &GRID_DBS {
        let y = f64::from(gain_to_norm(db)) * h;
        let (hex, opacity) = if db == 0.0 {
            (&zero_hex, "0.36")
        } else {
            (&grid_hex, "0.14")
        };
        write!(
            body,
            "<line x1=\"0\" y1=\"{y:.1}\" x2=\"{w:.1}\" y2=\"{y:.1}\" stroke=\"{hex}\" stroke-opacity=\"{opacity}\" stroke-width=\"1\"/>"
        )
        .ok()?;
    }

    let pts = sample_curve(eq, PREVIEW_SAMPLE_RATE, CURVE_SAMPLES);
    let zero_y = f64::from(gain_to_norm(0.0)) * h;
    let mut line_path = String::with_capacity(pts.len() * 14);
    for (idx, &(freq, db)) in pts.iter().enumerate() {
        let x = f64::from(freq_to_norm(freq)) * w;
        let clamped_db = db.clamp(-AXIS_GAIN_SPAN_DB, AXIS_GAIN_SPAN_DB);
        let y = f64::from(gain_to_norm(clamped_db)) * h;
        let cmd = if idx == 0 { 'M' } else { 'L' };
        write!(line_path, "{cmd} {x:.2} {y:.2} ").ok()?;
    }
    let area_path = format!("{line_path} L {w:.2} {zero_y:.2} L 0 {zero_y:.2} Z");

    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" viewBox=\"0 0 {w:.0} {h:.0}\" fill=\"none\">\
         <defs><linearGradient id=\"eq-fill\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\">\
         <stop offset=\"0%\" stop-color=\"{stroke_hex}\" stop-opacity=\"{fill_alpha}\"/>\
         <stop offset=\"100%\" stop-color=\"{stroke_hex}\" stop-opacity=\"0.02\"/></linearGradient></defs>\
         {body}\
         <path d=\"{area_path}\" fill=\"url(#eq-fill)\"/>\
         <path d=\"{line_path}\" stroke=\"{stroke_hex}\" stroke-opacity=\"{stroke_alpha}\" stroke-width=\"2.2\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>"
    ))
}

const CURVE_CACHE_CAP: usize = 16;

struct CurveCache(RefCell<Vec<(u64, Pixels)>>);

thread_local! {
    static CURVE_CACHE: CurveCache = const { CurveCache(RefCell::new(Vec::new())) };
}

fn fnv_bytes(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash ^= u64::from(b);
        *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

fn fnv_color(hash: &mut u64, c: Color) {
    for ch in [c.r, c.g, c.b, c.a] {
        fnv_bytes(hash, &ch.to_bits().to_le_bytes());
    }
}

fn curve_cache_key(
    eq: Option<&Equalizer>,
    stroke_color: Color,
    grid_color: Color,
    zero_color: Color,
    bypassed: bool,
) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    fnv_bytes(&mut hash, &[u8::from(bypassed)]);
    fnv_color(&mut hash, stroke_color);
    fnv_color(&mut hash, grid_color);
    fnv_color(&mut hash, zero_color);
    match eq {
        None => fnv_bytes(&mut hash, &[0]),
        Some(spec) => {
            fnv_bytes(&mut hash, &[1]);
            fnv_bytes(&mut hash, &spec.preamp.to_bits().to_le_bytes());
            fnv_bytes(&mut hash, &(spec.bands.len() as u64).to_le_bytes());
            for band in &spec.bands {
                fnv_bytes(&mut hash, &[band.kind as u8, u8::from(band.enabled)]);
                fnv_bytes(&mut hash, &band.frequency.to_bits().to_le_bytes());
                fnv_bytes(&mut hash, &band.gain.to_bits().to_le_bytes());
                fnv_bytes(&mut hash, &band.q.to_bits().to_le_bytes());
            }
        }
    }
    hash
}

/// Rasterizes the equalizer frequency response curve into a Retina-crisp Rune image element.
#[must_use]
pub fn render_curve_image(
    eq: Option<&Equalizer>,
    stroke_color: Color,
    grid_color: Color,
    zero_color: Color,
    bypassed: bool,
) -> El {
    let key = curve_cache_key(eq, stroke_color, grid_color, zero_color, bypassed);
    let cached = CURVE_CACHE.with(|cache| {
        let mut entries = cache.0.borrow_mut();
        let pos = entries.iter().position(|(k, _)| *k == key)?;
        let entry = entries.remove(pos);
        let pixels = entry.1.clone();
        entries.push(entry);
        Some(pixels)
    });
    let pixels = match cached {
        Some(p) => p,
        None => {
            let Some(svg) = build_curve_svg(eq, stroke_color, grid_color, zero_color, bypassed)
            else {
                return el().size(CURVE_WIDTH, CURVE_HEIGHT);
            };
            let max_side = (CURVE_WIDTH * 2.0).round() as u32;
            let opts = SvgRasterOptions::new(max_side);
            let Ok((rw, rh, rgba)) = svg_rgba_with_options(svg.as_bytes(), &opts) else {
                return el().size(CURVE_WIDTH, CURVE_HEIGHT);
            };
            let next = Pixels::from_rgba(rw, rh, rgba);
            CURVE_CACHE.with(|cache| {
                let mut entries = cache.0.borrow_mut();
                if entries.len() >= CURVE_CACHE_CAP {
                    entries.remove(0);
                }
                entries.push((key, next.clone()));
            });
            next
        }
    };
    el().size(CURVE_WIDTH, CURVE_HEIGHT)
        .shrink_by(0.0)
        .role("image")
        .pixels_fit(&pixels, SurfaceFit::Fit)
}
