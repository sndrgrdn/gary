#![allow(unsafe_code)]

//! Wallpaper lookup, setting, and 48×6 top-band luminance sampling for clear-bar AAA contrast.

use std::collections::BTreeMap;
use std::fs;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use gary_types::{DisplayId, Rgba};
use objc2::AnyThread;
use objc2_app_kit::{NSImage, NSScreen, NSWorkspace};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo, CGImageByteOrderInfo,
};
use objc2_foundation::{NSDictionary, NSString, NSURL};

type BandCacheMap = BTreeMap<(String, u128, u64), Rgba>;

static BAND_CACHE: Mutex<Option<BandCacheMap>> = Mutex::new(None);

fn first_wallpaper_path() -> Option<String> {
    let ws = NSWorkspace::sharedWorkspace();
    let mtm = objc2::MainThreadMarker::new()?;
    NSScreen::screens(mtm).iter().find_map(|screen| {
        ws.desktopImageURLForScreen(&screen)
            .and_then(|u| u.path())
            .map(|s| s.to_string())
    })
}

fn sample_image_top_band(image_path: &str) -> Option<Rgba> {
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
    {
        let lock = BAND_CACHE.lock();
        if let Ok(guard) = lock
            && let Some(ref map) = *guard
            && let Some(&cached) = map.get(&cache_key)
        {
            return Some(cached);
        }
    }
    let avg = objc2::rc::autoreleasepool(|_| {
        let ns_path = NSString::from_str(image_path);
        let img = NSImage::initWithContentsOfFile(NSImage::alloc(), &ns_path)?;
        // SAFETY: Passing null rect/context/hints retrieves the default `CGImage`.
        let cg_img =
            unsafe { img.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }?;
        let w = 48usize;
        let h = 6usize;
        let mut rgba = vec![0u8; w * h * 4];
        let cs = CGColorSpace::new_device_rgb()?;
        let bitmap_info =
            CGImageByteOrderInfo::Order32Big.0 | CGImageAlphaInfo::PremultipliedLast.0;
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
        Some(Rgba::from_u8(
            (sum_r / pixels) as u8,
            (sum_g / pixels) as u8,
            (sum_b / pixels) as u8,
            255,
        ))
    })?;
    let lock = BAND_CACHE.lock();
    if let Ok(mut guard) = lock {
        let map = guard.get_or_insert_with(BTreeMap::new);
        let evicted = (map.len() >= 16).then(|| std::mem::take(map));
        map.insert(cache_key, avg);
        drop(guard);
        drop(evicted);
    }
    Some(avg)
}

/// Samples the top band of the current wallpaper for `display`.
#[must_use]
pub fn sample_wallpaper_band(_display: &DisplayId) -> Option<Rgba> {
    let path = crate::desktop_wallpaper::active_wallpaper_path().or_else(first_wallpaper_path)?;
    sample_image_top_band(&path)
}

/// Sets the desktop wallpaper via the instant `kCGDesktopWindowLevel + 1` virtual layer
/// (coalescing native `NSWorkspace` Lock-Screen updates in the background).
pub fn set_wallpaper(image_path: &str) -> Result<(), String> {
    crate::desktop_wallpaper::request_set_wallpaper(image_path)
}

/// Applies `image_path` directly to every active `NSScreen` via `NSWorkspace` (main thread only).
pub(crate) fn set_wallpaper_native_on_main(image_path: &str) -> Result<(), String> {
    if image_path.is_empty() {
        return Err("wallpaper path is empty".to_owned());
    }
    let meta = fs::metadata(image_path).map_err(|e| format!("wallpaper {image_path}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("wallpaper path is not a file: {image_path}"));
    }
    let mtm = objc2::MainThreadMarker::new()
        .ok_or_else(|| "set_wallpaper must run on the main thread".to_owned())?;
    let ns_path = NSString::from_str(image_path);
    let url = NSURL::fileURLWithPath_isDirectory(&ns_path, false);
    let ws = NSWorkspace::sharedWorkspace();
    let options = NSDictionary::new();
    let screens = NSScreen::screens(mtm);
    if screens.is_empty() {
        return Err("no active screens for wallpaper update".to_owned());
    }
    for screen in screens.iter() {
        let current = ws
            .desktopImageURLForScreen(&screen)
            .and_then(|u| u.path())
            .map(|s| s.to_string());
        if current.as_deref() == Some(image_path) {
            continue;
        }
        // SAFETY: MainThreadMarker is held, `url` is a valid file URL, and `options` is empty.
        unsafe { ws.setDesktopImageURL_forScreen_options_error(&url, &screen, &options) }
            .map_err(|e| format!("setDesktopImageURL failed: {e}"))?;
    }
    Ok(())
}
