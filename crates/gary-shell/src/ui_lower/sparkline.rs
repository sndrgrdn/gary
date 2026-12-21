//! Bounded Retina sparkline SVG builder and raster cache.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use gary_types::{InvariantViolation, ensure};
use rune::{Color, El, Pixels, SvgRasterOptions, el, svg_rgba_with_options};

use super::icons::{IconCache, MIN_RASTER_PX, tinted_pixels};

const SPARKLINE_CACHE_LIMIT: usize = 32;
const MIN_SPARKLINE_W: f32 = 16.0;
const MAX_SPARKLINE_W: f32 = 640.0;
const MIN_SPARKLINE_H: f32 = 12.0;
const MAX_SPARKLINE_H: f32 = 256.0;
const MAX_SPARKLINE_RASTER_PX: u32 = 1280;

type SparklineCacheKey = (u64, usize, u32, u32);

/// Bounded raster cache for smooth cubic-bezier sparkline curves.
#[derive(Default)]
pub(super) struct SparklineCache {
    entries: BTreeMap<SparklineCacheKey, Pixels>,
}

impl SparklineCache {
    pub(super) const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }

    pub(super) fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.entries.len() <= SPARKLINE_CACHE_LIMIT,
            "IconCache",
            || {
                format!(
                    "sparklines {} > {SPARKLINE_CACHE_LIMIT}",
                    self.entries.len()
                )
            },
        )?;
        for (&(_, _, w_px, h_px), pixels) in &self.entries {
            ensure(
                w_px > 0
                    && h_px > 0
                    && w_px <= MAX_SPARKLINE_RASTER_PX
                    && h_px <= MAX_SPARKLINE_RASTER_PX,
                "IconCache",
                || format!("invalid sparkline cache key size {w_px}x{h_px}"),
            )?;
            let (w, h) = pixels.size();
            ensure(
                w > 0 && h > 0 && w <= MAX_SPARKLINE_RASTER_PX && h <= MAX_SPARKLINE_RASTER_PX,
                "IconCache",
                || format!("invalid sparkline raster size {w}x{h}"),
            )?;
        }
        Ok(())
    }
}

fn clamp_sparkline_size(width: f32, height: f32) -> (f32, f32) {
    let w = if width.is_finite() {
        width.clamp(MIN_SPARKLINE_W, MAX_SPARKLINE_W)
    } else {
        268.0
    };
    let h = if height.is_finite() {
        height.clamp(MIN_SPARKLINE_H, MAX_SPARKLINE_H)
    } else {
        68.0
    };
    (w, h)
}

fn hash_sparkline_values(values: &[f32]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &v in values {
        let bits = if !v.is_finite() {
            0x7fc0_0000u32
        } else if v == 0.0 {
            0.0f32.to_bits()
        } else {
            v.to_bits()
        };
        for byte in bits.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

const MIN_SPARKLINE_SPAN: f32 = 4.0;

fn compute_monotonic_tangents(pts: &[(f32, f32)]) -> Vec<f32> {
    let n = pts.len();
    let mut slopes = Vec::with_capacity(n.saturating_sub(1));
    for i in 0..n.saturating_sub(1) {
        let dx = (pts[i + 1].0 - pts[i].0).max(1e-4);
        slopes.push((pts[i + 1].1 - pts[i].1) / dx);
    }
    let mut tangents = vec![0.0f32; n];
    if n >= 2 {
        tangents[0] = slopes[0];
        tangents[n - 1] = slopes[n - 2];
        for i in 1..(n - 1) {
            if slopes[i - 1] * slopes[i] > 0.0 {
                tangents[i] = (slopes[i - 1] + slopes[i]) * 0.5;
            }
        }
        // Fritsch-Carlson clamp: zero tangents on flat segments and cap steepness so
        // curves never overshoot local extrema or wobble along plateaus.
        for i in 0..(n - 1) {
            let d = slopes[i];
            if d.abs() < 1e-6 {
                tangents[i] = 0.0;
                tangents[i + 1] = 0.0;
                continue;
            }
            let a = tangents[i] / d;
            let b = tangents[i + 1] / d;
            let s2 = a * a + b * b;
            if s2 > 9.0 {
                let tau = 3.0 / s2.sqrt();
                tangents[i] = tau * a * d;
                tangents[i + 1] = tau * b * d;
            }
        }
    }
    tangents
}

fn build_sparkline_svg(values: &[f32], w: f32, h: f32) -> Option<String> {
    let finite: Vec<f32> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.len() < 2 {
        return None;
    }
    let mut min_v = finite[0];
    let mut max_v = finite[0];
    for &v in &finite[1..] {
        if v < min_v {
            min_v = v;
        }
        if v > max_v {
            max_v = v;
        }
    }
    let pad_x = 4.0f32;
    let pad_y = 6.0f32;
    let plot_w = (w - pad_x * 2.0).max(1.0);
    let plot_h = (h - pad_y * 2.0).max(1.0);
    let raw_span = max_v - min_v;
    let eff_span = raw_span.max(MIN_SPARKLINE_SPAN);
    let mid_v = (min_v + max_v) * 0.5;
    let lo_v = mid_v - eff_span * 0.5;
    let denom = (finite.len() - 1) as f32;
    let pts: Vec<(f32, f32)> = finite
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let x = pad_x + plot_w * (i as f32 / denom);
            let y = if raw_span.abs() < 1e-4 {
                h * 0.5
            } else {
                pad_y + plot_h * (1.0 - (v - lo_v) / eff_span)
            };
            (x, y)
        })
        .collect();

    let tangents = compute_monotonic_tangents(&pts);
    let mut stroke_path = String::with_capacity(pts.len() * 42);
    write!(stroke_path, "M {:.2} {:.2}", pts[0].0, pts[0].1).ok()?;
    for i in 0..(pts.len() - 1) {
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let dx = p2.0 - p1.0;
        let lo_y = p1.1.min(p2.1);
        let hi_y = p1.1.max(p2.1);
        let c1x = p1.0 + dx / 3.0;
        let c1y = (p1.1 + tangents[i] * dx / 3.0).clamp(lo_y, hi_y);
        let c2x = p2.0 - dx / 3.0;
        let c2y = (p2.1 - tangents[i + 1] * dx / 3.0).clamp(lo_y, hi_y);
        write!(
            stroke_path,
            " C {:.2} {:.2}, {:.2} {:.2}, {:.2} {:.2}",
            c1x, c1y, c2x, c2y, p2.0, p2.1
        )
        .ok()?;
    }

    let first_x = pts[0].0;
    let last_x = pts[pts.len() - 1].0;
    let area_path = format!("{stroke_path} L {last_x:.2} {h:.2} L {first_x:.2} {h:.2} Z");

    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w:.0}" height="{h:.0}" viewBox="0 0 {w:.0} {h:.0}" fill="none"><defs><linearGradient id="spark-fill" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="#ffffff" stop-opacity="0.22"/><stop offset="100%" stop-color="#ffffff" stop-opacity="0.0"/></linearGradient></defs><path d="{area_path}" fill="url(#spark-fill)"/><path d="{stroke_path}" stroke="#ffffff" stroke-width="2.0" stroke-linecap="round" stroke-linejoin="round"/></svg>"##
    ))
}

/// Renders a smooth cubic-bezier sparkline into a Retina-crisp cached Rune [`El`].
#[must_use]
pub fn render_sparkline_with_cache(
    cache: &mut IconCache,
    values: &[f32],
    width: f32,
    height: f32,
    color: Color,
) -> El {
    let (w, h) = clamp_sparkline_size(width, height);
    let w_px = (w * 2.0)
        .round()
        .clamp(MIN_RASTER_PX as f32, MAX_SPARKLINE_RASTER_PX as f32) as u32;
    let h_px = (h * 2.0)
        .round()
        .clamp(MIN_RASTER_PX as f32, MAX_SPARKLINE_RASTER_PX as f32) as u32;
    let key = (hash_sparkline_values(values), values.len(), w_px, h_px);
    if let Some(pixels) = cache.sparklines.entries.get(&key) {
        return tinted_pixels(w, h, pixels, color);
    }
    let Some(svg) = build_sparkline_svg(values, w, h) else {
        return el().size(w, h).shrink_by(0.0);
    };
    let max_side = w_px.max(h_px);
    let opts = SvgRasterOptions::new(max_side);
    match svg_rgba_with_options(svg.as_bytes(), &opts) {
        Ok((rw, rh, rgba)) => {
            let pixels = Pixels::from_rgba(rw, rh, rgba);
            if cache.sparklines.entries.len() >= SPARKLINE_CACHE_LIMIT {
                cache.sparklines.entries.clear();
            }
            cache.sparklines.entries.insert(key, pixels.clone());
            tinted_pixels(w, h, &pixels, color)
        }
        Err(_) => el().size(w, h).shrink_by(0.0),
    }
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::*;

    #[tear_pbt::test]
    fn render_sparkline_handles_hostile_floats_and_caches_safely() {
        let hostile = gens::constant_from([
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -40.0,
            -0.0,
            0.0,
            6.5,
            7.0,
            1e5,
        ]);
        let g = gens::tuple((gens::vec(hostile.clone(), 0..=8), hostile.clone(), hostile));
        property(g, |_cx, (values, w, h)| {
            let mut cache = IconCache::new();
            let color = Color::srgba_u8(255, 255, 255, 220);
            let _el = render_sparkline_with_cache(&mut cache, &values, w, h, color);
            let _el2 = render_sparkline_with_cache(&mut cache, &values, w, h, color);
            prop_assert!(cache.check_invariants().is_ok());
            let finite_count = values.iter().filter(|v| v.is_finite()).count();
            if finite_count < 2 {
                prop_assert!(cache.sparklines.entries.is_empty());
            } else {
                prop_assert_eq!(cache.sparklines.entries.len(), 1);
            }
        })
        .check();
    }
}
