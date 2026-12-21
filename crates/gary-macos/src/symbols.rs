#![allow(unsafe_code)]

//! SF Symbol and app icon rasterization to straight-alpha RGBA8 pixels (`gary_types::RasterImage`).

use gary_types::RasterImage;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{
    NSCompositingOperation, NSFontWeightRegular, NSGraphicsContext, NSImage,
    NSImageSymbolConfiguration, NSWorkspace,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo, CGImageByteOrderInfo,
    CGInterpolationQuality,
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
            mut rgba,
            width,
            height,
        } = self;
        drop(ctx);
        unpremultiply_rgba_in_place(&mut rgba);
        RasterImage {
            width,
            height,
            rgba,
        }
    }
}

fn unpremultiply_rgba_in_place(rgba: &mut [u8]) {
    let (pixels, _tail) = rgba.as_chunks_mut::<4>();
    for px in pixels {
        let a = u32::from(px[3]);
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else if a < 255 {
            let half = a / 2;
            px[0] = ((u32::from(px[0]) * 255 + half) / a).min(255) as u8;
            px[1] = ((u32::from(px[1]) * 255 + half) / a).min(255) as u8;
            px[2] = ((u32::from(px[2]) * 255 + half) / a).min(255) as u8;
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

fn rasterize_ns_image(img: &NSImage, layout: SymbolLayout) -> Option<RasterImage> {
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
}

/// Rasterizes a macOS SF Symbol at `point_size` and display `scale` into straight-alpha RGBA8.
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
        rasterize_ns_image(&img, layout)
    })
}

/// Rasterizes the macOS icon for `app_path` at `point_size` and display `scale` into
/// straight-alpha RGBA8.
#[must_use]
pub fn rasterize_app_icon(app_path: &str, point_size: f64, scale: usize) -> Option<RasterImage> {
    if app_path.is_empty() || !point_size.is_finite() || point_size <= 0.0 || scale == 0 {
        return None;
    }
    let clamped_pt = point_size.min(MAX_POINT_SIZE);
    autoreleasepool(|_| {
        let ns_path = NSString::from_str(app_path);
        let img = NSWorkspace::sharedWorkspace().iconForFile(&ns_path);
        let layout = compute_symbol_layout(clamped_pt, clamped_pt, scale)?;
        rasterize_ns_image(&img, layout)
    })
}
