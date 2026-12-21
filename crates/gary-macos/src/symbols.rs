#![allow(unsafe_code)]

//! SF Symbol rasterization to premultiplied RGBA8 pixels (`gary_types::RasterImage`).

use gary_types::RasterImage;
use objc2_app_kit::{NSFontWeightRegular, NSImage, NSImageSymbolConfiguration};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
};
use objc2_foundation::NSString;

pub(crate) fn rasterize_cg_image(
    cg_img: &CGImage,
    width: usize,
    height: usize,
) -> Option<RasterImage> {
    let mut rgba = vec![0u8; width.checked_mul(height)?.checked_mul(4)?];
    let cs = CGColorSpace::new_device_rgb()?;
    let bitmap_info = CGImageByteOrderInfo::Order32Big.0 | CGImageAlphaInfo::PremultipliedLast.0;
    // SAFETY: `rgba` is a valid mutable allocation of `width * height * 4` bytes alive for `ctx`'s scope.
    let ctx = unsafe {
        CGBitmapContextCreate(
            rgba.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            Some(&cs),
            bitmap_info,
        )
    }?;
    let rect = CGRect::new(
        CGPoint::new(0.0, 0.0),
        CGSize::new(width as f64, height as f64),
    );
    CGContext::draw_image(Some(&ctx), rect, Some(cg_img));
    Some(RasterImage {
        width: width as u32,
        height: height as u32,
        rgba,
    })
}

/// Rasterizes a macOS SF Symbol at `point_size` and display `scale` into premultiplied RGBA8.
#[must_use]
pub fn rasterize_sf_symbol(name: &str, point_size: f64, scale: usize) -> Option<RasterImage> {
    if name.is_empty() || !point_size.is_finite() || point_size <= 0.0 || scale == 0 {
        return None;
    }
    let ns_name = NSString::from_str(name);
    let base = NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns_name, None)?;
    // SAFETY: `NSFontWeightRegular` is an immutable AppKit float constant symbol.
    let weight = unsafe { NSFontWeightRegular };
    let cfg = NSImageSymbolConfiguration::configurationWithPointSize_weight(point_size, weight);
    let img = base.imageWithSymbolConfiguration(&cfg).unwrap_or(base);
    let size = img.size();
    let w = ((size.width.max(1.0) * scale as f64).ceil() as usize).clamp(1, 512);
    let h = ((size.height.max(1.0) * scale as f64).ceil() as usize).clamp(1, 512);

    // SAFETY: Passing null rect/context/hints requests the default `CGImage` representation.
    let cg_img =
        unsafe { img.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }?;
    rasterize_cg_image(&cg_img, w, h)
}
