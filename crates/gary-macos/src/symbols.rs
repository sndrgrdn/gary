#![allow(unsafe_code)]

//! SF Symbol rasterization to premultiplied RGBA8 pixels (`gary_types::RasterImage`).

use gary_types::RasterImage;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{
    NSCompositingOperation, NSFontWeightRegular, NSGraphicsContext, NSImage,
    NSImageSymbolConfiguration,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, CGInterpolationQuality,
};
use objc2_foundation::NSString;

const MAX_POINT_SIZE: f64 = 512.0;
const MAX_SCALE: usize = 4;
const MAX_PIXEL_DIM: usize = 512;

struct RgbaBitmapContext {
    ctx: CFRetained<CGContext>,
    rgba: Vec<u8>,
    width: u32,
    height: u32,
}

impl RgbaBitmapContext {
    fn new(width: usize, height: usize) -> Option<Self> {
        if width == 0 || height == 0 || width > MAX_PIXEL_DIM || height > MAX_PIXEL_DIM {
            return None;
        }
        let width_u32 = u32::try_from(width).ok()?;
        let height_u32 = u32::try_from(height).ok()?;
        let bytes_per_row = width.checked_mul(4)?;
        let byte_len = bytes_per_row.checked_mul(height)?;
        let mut rgba = vec![0u8; byte_len];
        let cs = CGColorSpace::new_device_rgb()?;
        let bitmap_info =
            CGImageByteOrderInfo::Order32Big.0 | CGImageAlphaInfo::PremultipliedLast.0;
        // SAFETY: `rgba` is a valid heap allocation of `width * height * 4` bytes that is never
        // reallocated while `ctx` exists; `ctx` is dropped before `rgba` in both field drop order
        // and `into_raster_image`.
        let ctx = unsafe {
            CGBitmapContextCreate(
                rgba.as_mut_ptr().cast(),
                width,
                height,
                8,
                bytes_per_row,
                Some(&cs),
                bitmap_info,
            )
        }?;
        Some(Self {
            ctx,
            rgba,
            width: width_u32,
            height: height_u32,
        })
    }

    fn cg_context(&self) -> &CGContext {
        &self.ctx
    }

    fn into_raster_image(self) -> RasterImage {
        let Self {
            ctx,
            rgba,
            width,
            height,
        } = self;
        drop(ctx);
        RasterImage {
            width,
            height,
            rgba,
        }
    }
}

struct CurrentGraphicsContextGuard {
    previous: Option<Retained<NSGraphicsContext>>,
}

impl CurrentGraphicsContextGuard {
    fn push(ctx: &NSGraphicsContext) -> Self {
        let previous = NSGraphicsContext::currentContext();
        NSGraphicsContext::setCurrentContext(Some(ctx));
        Self { previous }
    }
}

impl Drop for CurrentGraphicsContextGuard {
    fn drop(&mut self) {
        NSGraphicsContext::setCurrentContext(self.previous.as_deref());
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct SymbolLayout {
    width_px: usize,
    height_px: usize,
    draw_scale: f64,
    dst_rect: CGRect,
}

fn compute_symbol_layout(width_pt: f64, height_pt: f64, scale: usize) -> Option<SymbolLayout> {
    if !width_pt.is_finite()
        || !height_pt.is_finite()
        || width_pt <= 0.0
        || height_pt <= 0.0
        || scale == 0
    {
        return None;
    }
    let eff_scale = scale.min(MAX_SCALE) as f64;
    let longest_pt = width_pt.max(height_pt);
    let draw_scale = eff_scale.min(MAX_PIXEL_DIM as f64 / longest_pt);
    if !draw_scale.is_finite() || draw_scale <= 0.0 {
        return None;
    }
    let width_px = ((width_pt * draw_scale).ceil() as usize).clamp(1, MAX_PIXEL_DIM);
    let height_px = ((height_pt * draw_scale).ceil() as usize).clamp(1, MAX_PIXEL_DIM);
    let canvas_w_pt = width_px as f64 / draw_scale;
    let canvas_h_pt = height_px as f64 / draw_scale;
    let dst_rect = CGRect::new(
        CGPoint::new(
            (canvas_w_pt - width_pt).max(0.0) * 0.5,
            (canvas_h_pt - height_pt).max(0.0) * 0.5,
        ),
        CGSize::new(width_pt, height_pt),
    );
    Some(SymbolLayout {
        width_px,
        height_px,
        draw_scale,
        dst_rect,
    })
}

pub(crate) fn rasterize_cg_image(
    cg_img: &CGImage,
    width: usize,
    height: usize,
) -> Option<RasterImage> {
    let bitmap = RgbaBitmapContext::new(width, height)?;
    let rect = CGRect::new(
        CGPoint::new(0.0, 0.0),
        CGSize::new(width as f64, height as f64),
    );
    CGContext::draw_image(Some(bitmap.cg_context()), rect, Some(cg_img));
    Some(bitmap.into_raster_image())
}

/// Rasterizes a macOS SF Symbol at `point_size` and display `scale` into premultiplied RGBA8.
#[must_use]
pub fn rasterize_sf_symbol(name: &str, point_size: f64, scale: usize) -> Option<RasterImage> {
    if name.is_empty() || !point_size.is_finite() || point_size <= 0.0 || scale == 0 {
        return None;
    }
    let clamped_pt = point_size.min(MAX_POINT_SIZE);
    autoreleasepool(|_| {
        let ns_name = NSString::from_str(name);
        let base = NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns_name, None)?;
        // SAFETY: `NSFontWeightRegular` is an immutable AppKit float constant symbol.
        let weight = unsafe { NSFontWeightRegular };
        let cfg = NSImageSymbolConfiguration::configurationWithPointSize_weight(clamped_pt, weight);
        let img = base.imageWithSymbolConfiguration(&cfg).unwrap_or(base);
        let size = img.size();
        let layout = compute_symbol_layout(size.width, size.height, scale)?;

        let bitmap = RgbaBitmapContext::new(layout.width_px, layout.height_px)?;
        let cg = bitmap.cg_context();
        CGContext::set_allows_antialiasing(Some(cg), true);
        CGContext::set_should_antialias(Some(cg), true);
        CGContext::set_interpolation_quality(Some(cg), CGInterpolationQuality::High);
        CGContext::scale_ctm(Some(cg), layout.draw_scale, layout.draw_scale);

        let ns_ctx = NSGraphicsContext::graphicsContextWithCGContext_flipped(cg, false);
        {
            let _guard = CurrentGraphicsContextGuard::push(&ns_ctx);
            img.drawInRect_fromRect_operation_fraction(
                layout.dst_rect,
                CGRect::ZERO,
                NSCompositingOperation::SourceOver,
                1.0,
            );
            ns_ctx.flushGraphics();
        }
        drop(ns_ctx);
        Some(bitmap.into_raster_image())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_alpha_span(img: &RasterImage, y: u32) -> Option<(u32, u32)> {
        let mut min_x = u32::MAX;
        let mut max_x = 0u32;
        for x in 0..img.width {
            let idx = ((y * img.width + x) * 4 + 3) as usize;
            if img.rgba[idx] > 16 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
            }
        }
        (min_x <= max_x).then_some((min_x, max_x))
    }

    #[test]
    fn layout_preserves_aspect_ratio_and_clamps_without_squashing() {
        let normal = compute_symbol_layout(22.0, 12.0, 2).expect("valid layout");
        assert_eq!((normal.width_px, normal.height_px), (44, 24));
        assert!((normal.draw_scale - 2.0).abs() < f64::EPSILON);

        let hidpi3 = compute_symbol_layout(22.0, 12.0, 3).expect("valid 3x layout");
        assert_eq!((hidpi3.width_px, hidpi3.height_px), (66, 36));
        assert!((hidpi3.draw_scale - 3.0).abs() < f64::EPSILON);

        let oversized = compute_symbol_layout(400.0, 200.0, 4).expect("clamped layout");
        assert_eq!(oversized.width_px, MAX_PIXEL_DIM);
        assert_eq!(oversized.height_px, MAX_PIXEL_DIM / 2);

        let huge_scale = compute_symbol_layout(16.0, 16.0, usize::MAX).expect("scale clamped");
        assert_eq!((huge_scale.width_px, huge_scale.height_px), (64, 64));

        assert!(compute_symbol_layout(0.0, 10.0, 2).is_none());
        assert!(compute_symbol_layout(10.0, -1.0, 2).is_none());
        assert!(compute_symbol_layout(f64::NAN, 10.0, 2).is_none());
        assert!(compute_symbol_layout(f64::INFINITY, 10.0, 2).is_none());
        assert!(compute_symbol_layout(10.0, 10.0, 0).is_none());
    }

    #[test]
    fn rasterize_rejects_invalid_and_clamps_extreme_inputs() {
        assert!(rasterize_sf_symbol("", 14.0, 2).is_none());
        assert!(rasterize_sf_symbol("battery.100", 0.0, 2).is_none());
        assert!(rasterize_sf_symbol("battery.100", -4.0, 2).is_none());
        assert!(rasterize_sf_symbol("battery.100", f64::NAN, 2).is_none());
        assert!(rasterize_sf_symbol("battery.100", f64::INFINITY, 2).is_none());
        assert!(rasterize_sf_symbol("battery.100", 14.0, 0).is_none());
        assert!(rasterize_sf_symbol("nonexistent.symbol.gary.invalid", 14.0, 2).is_none());

        let huge = rasterize_sf_symbol("battery.100", 10_000.0, 99).expect("clamped huge");
        assert!(huge.width <= MAX_PIXEL_DIM as u32);
        assert!(huge.height <= MAX_PIXEL_DIM as u32);
        assert!(huge.width > huge.height);
    }

    #[test]
    fn wide_symbols_preserve_aspect_ratio_and_scale_linearly() {
        for sym in [
            "battery.100",
            "speaker.wave.3.fill",
            "wifi",
            "cup.and.saucer.fill",
        ] {
            let s1 = rasterize_sf_symbol(sym, 16.0, 1).expect("1x symbol");
            let s2 = rasterize_sf_symbol(sym, 16.0, 2).expect("2x symbol");
            let s3 = rasterize_sf_symbol(sym, 16.0, 3).expect("3x symbol");

            assert!(
                s2.width > s2.height,
                "{sym} must stay wide, got {}x{}",
                s2.width,
                s2.height
            );
            assert!(
                s2.width >= s1.width.saturating_mul(2).saturating_sub(1),
                "{sym} 2x width {} too small vs 1x {}",
                s2.width,
                s1.width
            );
            assert!(
                s3.width >= s1.width.saturating_mul(3).saturating_sub(2),
                "{sym} 3x width {} too small vs 1x {}",
                s3.width,
                s1.width
            );
            assert!(
                s2.rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 200),
                "{sym} must draw opaque pixels"
            );
        }
    }

    #[test]
    fn hidpi_render_has_crisp_single_pixel_edges() {
        let s3 = rasterize_sf_symbol("battery.100", 16.0, 3).expect("battery 3x");
        let w = s3.width as usize;
        let h = s3.height as usize;
        let mut max_step = 0u8;
        for y in 0..h {
            for x in 1..w {
                let a0 = s3.rgba[(y * w + (x - 1)) * 4 + 3];
                let a1 = s3.rgba[(y * w + x) * 4 + 3];
                max_step = max_step.max(a0.abs_diff(a1));
            }
        }
        assert!(
            max_step >= 180,
            "expected crisp 3x vector edge transitions (max alpha step >= 180), got {max_step}"
        );
    }

    #[test]
    fn rendered_symbol_is_upright_not_flipped() {
        let wifi = rasterize_sf_symbol("wifi", 24.0, 2).expect("wifi 2x");
        let top_max_span = (0..wifi.height / 2)
            .filter_map(|y| row_alpha_span(&wifi, y).map(|(a, b)| b - a))
            .max()
            .unwrap_or(0);
        let bottom_max_span = (wifi.height * 3 / 4..wifi.height)
            .filter_map(|y| row_alpha_span(&wifi, y).map(|(a, b)| b - a))
            .max()
            .unwrap_or(0);
        assert!(
            top_max_span > bottom_max_span * 2,
            "wifi top arc span ({top_max_span}) should be much wider than bottom dot ({bottom_max_span})"
        );
    }
}
