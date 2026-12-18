#![allow(unsafe_code)]

//! Read-only CoreGraphics display enumeration mapped into `gary_types::DisplayInfo`.

use gary_types::{DisplayId, DisplayInfo, Rect};
use objc2_core_graphics::{CGDisplayBounds, CGGetActiveDisplayList, CGMainDisplayID};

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
    // Put main display first so index 0 always corresponds to `is_main()`.
    ordered.sort_by_key(|&id| (id != main_id, id));

    let mut out = Vec::with_capacity(ordered.len());
    for (index, cg_id) in ordered.into_iter().enumerate() {
        let bounds = CGDisplayBounds(cg_id);
        let Ok(id) = DisplayId::parse(format!("cg-{cg_id}")) else {
            continue;
        };
        out.push(DisplayInfo {
            id,
            index,
            frame: Rect::new(
                bounds.origin.x,
                bounds.origin.y,
                bounds.size.width.max(0.0),
                bounds.size.height.max(0.0),
            ),
            band: 32.0,
            notch: None,
            refresh_rate: 120,
        });
    }
    out
}

/// Returns the numeric `CGDirectDisplayID` for the primary display.
#[must_use]
pub fn main_display_cg_id() -> u32 {
    CGMainDisplayID()
}
