#![allow(unsafe_code)]

//! Native AppKit `NSColorSampler` screen eyedropper returning sRGB `#rrggbb` or `None` on Escape.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use block2::RcBlock;
use objc2_app_kit::{NSColor, NSColorSampler, NSColorSpace};
use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};

/// Presents macOS's native screen color sampler and returns `#rrggbb` (or `None` on Escape).
/// Must be called from the main UI thread so AppKit can present the magnifier loupe.
pub fn pick_color() -> Result<Option<String>, String> {
    if objc2::MainThreadMarker::new().is_none() {
        return Err("colorpicker.pick must run on the main UI thread".to_owned());
    }

    let result_slot: Arc<Mutex<Option<Option<String>>>> = Arc::new(Mutex::new(None));
    let slot_cb = Arc::clone(&result_slot);

    let block = RcBlock::new(move |color_ptr: *mut NSColor| {
        let hex = if color_ptr.is_null() {
            None
        } else {
            // SAFETY: Non-null `NSColor *` passed by AppKit `NSColorSampler` completion handler.
            let color = unsafe { &*color_ptr };
            let srgb = color.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace());
            srgb.map(|c| {
                let to_u8 = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                format!(
                    "#{:02x}{:02x}{:02x}",
                    to_u8(c.redComponent()),
                    to_u8(c.greenComponent()),
                    to_u8(c.blueComponent()),
                )
            })
        };
        if let Ok(mut g) = slot_cb.lock() {
            *g = Some(hex);
        }
        if let Some(rl) = CFRunLoop::current() {
            rl.stop();
        }
    });

    let sampler = NSColorSampler::new();
    // SAFETY: Valid `NSColorSampler` on main thread with heap-retained `RcBlock`.
    unsafe { sampler.showSamplerWithSelectionHandler(&block) };

    for _ in 0..3000 {
        if let Ok(g) = result_slot.lock()
            && let Some(ref result) = *g
        {
            return Ok(result.clone());
        }
        // SAFETY: `kCFRunLoopDefaultMode` is a constant system CFString; pumps for 20 ms max.
        unsafe {
            CFRunLoop::run_in_mode(
                kCFRunLoopDefaultMode,
                Duration::from_millis(20).as_secs_f64(),
                true,
            );
        }
    }
    Ok(None)
}
