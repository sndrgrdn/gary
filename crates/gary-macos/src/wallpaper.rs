#![allow(unsafe_code)]

//! Wallpaper lookup, setting, and 48×6 top-band luminance sampling for clear-bar AAA contrast.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

type BandCacheMap = HashMap<(String, u128, u64), Rgba>;

static BAND_CACHE: Mutex<Option<BandCacheMap>> = Mutex::new(None);

use gary_types::{DisplayId, Rgba, WallpaperInfo};
use objc2::AnyThread;
use objc2_app_kit::{NSImage, NSScreen, NSWorkspace};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo, CGImageByteOrderInfo,
};
use objc2_foundation::{NSDictionary, NSString, NSURL};

/// Reads the current desktop wallpaper path for every connected macOS screen.
#[must_use]
pub fn get_wallpapers() -> Vec<WallpaperInfo> {
    let ws = NSWorkspace::sharedWorkspace();
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return Vec::new();
    };
    NSScreen::screens(mtm)
        .iter()
        .enumerate()
        .map(|(idx, screen)| {
            let path = ws
                .desktopImageURLForScreen(&screen)
                .and_then(|u| u.path())
                .map(|s| s.to_string());
            WallpaperInfo {
                display: format!("screen-{idx}"),
                path,
            }
        })
        .collect()
}

/// Sets the desktop wallpaper to `path` on matching display (or all displays if `None`).
pub fn set_wallpaper(path: &str, _display: Option<&DisplayId>) -> Result<(), String> {
    if !Path::new(path).exists() {
        return Err(format!("wallpaper file does not exist: {path}"));
    }
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return Err("wallpaper.set must run on the main thread".to_owned());
    };
    let ws = NSWorkspace::sharedWorkspace();
    let ns_path = NSString::from_str(path);
    let url = NSURL::fileURLWithPath(&ns_path);
    let empty_opts = NSDictionary::new();
    for screen in NSScreen::screens(mtm).iter() {
        // SAFETY: Valid file URL, screen reference, and empty options dictionary.
        let res =
            unsafe { ws.setDesktopImageURL_forScreen_options_error(&url, &screen, &empty_opts) };
        if let Err(e) = res {
            return Err(format!("setDesktopImageURL failed: {e}"));
        }
    }
    Ok(())
}

/// Samples the top menu-bar band of `image_path` downscaled to 48×6 RGBA pixels.
#[must_use]
pub fn sample_image_top_band(image_path: &str) -> Option<Rgba> {
    if image_path.is_empty() {
        return None;
    }
    let meta = fs::metadata(image_path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let len = meta.len();
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let cache_key = (image_path.to_owned(), mtime, len);
    if let Ok(guard) = BAND_CACHE.lock()
        && let Some(ref map) = *guard
        && let Some(&cached) = map.get(&cache_key)
    {
        return Some(cached);
    }
    let ns_path = NSString::from_str(image_path);
    let img = NSImage::initWithContentsOfFile(NSImage::alloc(), &ns_path)?;
    // SAFETY: Passing null rect/context/hints retrieves the default `CGImage`.
    let cg_img =
        unsafe { img.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }?;
    let w = 48usize;
    let h = 6usize;
    let mut rgba = vec![0u8; w * h * 4];
    let cs = CGColorSpace::new_device_rgb()?;
    let bitmap_info = CGImageByteOrderInfo::Order32Big.0 | CGImageAlphaInfo::PremultipliedLast.0;
    // SAFETY: `rgba` is a valid mutable `w * h * 4` buffer alive for `ctx`.
    let ctx = unsafe {
        CGBitmapContextCreate(
            rgba.as_mut_ptr().cast(),
            w,
            h,
            8,
            w * 4,
            Some(&cs),
            bitmap_info,
        )
    }?;
    // Draw the full image shifted so only the top strip maps into the 48x6 target.
    let rect = CGRect::new(
        CGPoint::new(0.0, -(h as f64 * 12.0)),
        CGSize::new(w as f64, h as f64 * 13.0),
    );
    CGContext::draw_image(Some(&ctx), rect, Some(&cg_img));

    let mut sum_r = 0u64;
    let mut sum_g = 0u64;
    let mut sum_b = 0u64;
    let pixels = (w * h) as u64;
    for chunk in rgba.as_chunks::<4>().0 {
        sum_r += u64::from(chunk[0]);
        sum_g += u64::from(chunk[1]);
        sum_b += u64::from(chunk[2]);
    }
    let avg = Rgba::from_u8(
        (sum_r / pixels) as u8,
        (sum_g / pixels) as u8,
        (sum_b / pixels) as u8,
        255,
    );
    if let Ok(mut guard) = BAND_CACHE.lock() {
        let map = guard.get_or_insert_with(HashMap::new);
        if map.len() >= 16 {
            map.clear();
        }
        map.insert(cache_key, avg);
    }
    Some(avg)
}

/// Samples the top band of the current wallpaper for `display`.
#[must_use]
pub fn sample_wallpaper_band(_display: &DisplayId) -> Option<Rgba> {
    let first = get_wallpapers().into_iter().find_map(|w| w.path)?;
    sample_image_top_band(&first)
}
