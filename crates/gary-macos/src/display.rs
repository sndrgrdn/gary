#![allow(unsafe_code)]

//! Read-only CoreGraphics + AppKit display enumeration mapped into `gary_types::DisplayInfo`.

use gary_types::{DisplayId, DisplayInfo, NotchRange, Rect};
use objc2_app_kit::NSScreen;
use objc2_core_graphics::{
    CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode, CGGetActiveDisplayList,
    CGMainDisplayID,
};
use objc2_foundation::{NSNumber, NSString};

fn display_refresh_rate(cg_id: u32) -> u32 {
    let Some(mode) = CGDisplayCopyDisplayMode(cg_id) else {
        return 60;
    };
    let rate = CGDisplayMode::refresh_rate(Some(&mode));
    if rate.is_finite() && rate >= 24.0 {
        rate.round() as u32
    } else {
        // Apple Silicon built-in ProMotion panels report 0 Hz from CGDisplayModeGetRefreshRate.
        120
    }
}

fn screen_band_and_notch(cg_id: u32, width: f64) -> (f64, Option<NotchRange>) {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return (32.0, None);
    };
    let key = NSString::from_str("NSScreenNumber");
    for screen in NSScreen::screens(mtm).iter() {
        let desc = screen.deviceDescription();
        let num = desc
            .objectForKey(&key)
            .and_then(|v| v.downcast::<NSNumber>().ok())
            .map(|n| n.unsignedIntValue());
        if num != Some(cg_id) {
            continue;
        }
        let insets = screen.safeAreaInsets();
        let top = insets.top;
        if top > 1.0 && top.is_finite() {
            let left_aux = screen.auxiliaryTopLeftArea();
            let right_aux = screen.auxiliaryTopRightArea();
            let notch = if left_aux.size.width > 0.0 && right_aux.size.width > 0.0 {
                let start = left_aux.size.width;
                let end = (width - right_aux.size.width).max(start);
                NotchRange::new(start, end)
            } else {
                None
            };
            return (top, notch);
        }
        return (32.0, None);
    }
    (32.0, None)
}

/// Enumerates all active macOS displays without initializing AppKit windows.
#[must_use]
pub fn snapshot_displays() -> Vec<DisplayInfo> {
    let mut ids = [0u32; 32];
    let mut count = 0u32;
    // SAFETY: `ids` has capacity 32 matching `max_displays`; `count` is a valid aligned pointer.
    let err = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &raw mut count) };
    if err.0 != 0 {
        return Vec::new();
    }
    let main_id = CGMainDisplayID();
    let n = (count as usize).min(ids.len());
    let mut ordered: Vec<u32> = ids[..n].to_vec();
    ordered.sort_by_key(|&id| (id != main_id, id));

    let mut out = Vec::with_capacity(ordered.len());
    for (index, cg_id) in ordered.into_iter().enumerate() {
        let bounds = CGDisplayBounds(cg_id);
        let Ok(id) = DisplayId::parse(format!("cg-{cg_id}")) else {
            continue;
        };
        let width = bounds.size.width.max(0.0);
        let height = bounds.size.height.max(0.0);
        let (band, notch) = screen_band_and_notch(cg_id, width);
        out.push(DisplayInfo {
            id,
            index,
            frame: Rect::new(bounds.origin.x, bounds.origin.y, width, height),
            band,
            notch,
            refresh_rate: display_refresh_rate(cg_id),
        });
    }
    out
}

/// Returns the numeric `CGDirectDisplayID` for the primary display.
#[must_use]
pub fn main_display_cg_id() -> u32 {
    CGMainDisplayID()
}
