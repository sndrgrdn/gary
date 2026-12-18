#![allow(unsafe_code)]

//! Non-blocking CoreGraphics menu-bar status-item tray enumerator (`CGWindowListCopyWindowInfo`
//! at `CGStatusWindowLevel == 25`) + `CGEvent` click activation with 2s TTL cache.

use std::ptr::NonNull;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use gary_types::{TrayItem, TrayPressButton, TrayPressOptions, TraySnapshot};
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation, CGEventType,
    CGMouseButton, CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID,
};

static TRAY_CACHE: Mutex<Option<(Instant, TraySnapshot)>> = Mutex::new(None);

const STATUS_WINDOW_LAYER: i64 = 25;

fn dict_i64(dict: &CFDictionary<CFString, CFType>, key: &str) -> Option<i64> {
    let k = CFString::from_str(key);
    let val = dict.get(&k)?;
    let num = val.downcast::<CFNumber>().ok()?;
    num.as_i64()
}

fn dict_str(dict: &CFDictionary<CFString, CFType>, key: &str) -> Option<String> {
    let k = CFString::from_str(key);
    let val = dict.get(&k)?;
    val.downcast::<CFString>().ok().map(|s| s.to_string())
}

fn dict_f64(dict: &CFDictionary<CFString, CFType>, key: &str) -> Option<f64> {
    let k = CFString::from_str(key);
    let val = dict.get(&k)?;
    let num = val.downcast::<CFNumber>().ok()?;
    num.as_f64().or_else(|| num.as_i64().map(|v| v as f64))
}

fn dict_bounds(dict: &CFDictionary<CFString, CFType>) -> Option<CGRect> {
    let k = CFString::from_str("kCGWindowBounds");
    let val = dict.get(&k)?;
    let raw = val.downcast::<CFDictionary>().ok()?;
    // SAFETY: `kCGWindowBounds` is a CFDictionary mapping CFString keys ("X","Y","Width","Height") to CFNumber.
    let bdict: &CFDictionary<CFString, CFType> =
        unsafe { &*(&*raw as *const CFDictionary as *const CFDictionary<CFString, CFType>) };
    Some(CGRect::new(
        CGPoint::new(dict_f64(bdict, "X")?, dict_f64(bdict, "Y")?),
        CGSize::new(dict_f64(bdict, "Width")?, dict_f64(bdict, "Height")?),
    ))
}

/// Enumerates visible menu-bar tray status items (2s cache, zero blocking AX IPC).
#[must_use]
pub fn tray_snapshot() -> TraySnapshot {
    #[expect(
        clippy::disallowed_methods,
        reason = "macOS tray adapter caches WindowServer status-item enumeration"
    )]
    let now = Instant::now();
    if let Ok(g) = TRAY_CACHE.lock()
        && let Some((at, ref snap)) = *g
        && now.duration_since(at) < Duration::from_secs(2)
    {
        return snap.clone();
    }

    let snap = read_tray_native();
    if let Ok(mut g) = TRAY_CACHE.lock() {
        *g = Some((now, snap.clone()));
    }
    snap
}

fn read_tray_native() -> TraySnapshot {
    let opts = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(list_raw) = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) else {
        return TraySnapshot {
            available: false,
            reason: Some("CGWindowListCopyWindowInfo returned null".to_owned()),
            items: Vec::new(),
        };
    };
    let count = list_raw.count();
    let mut items = Vec::new();
    for i in 0..count {
        // SAFETY: `i < count` within valid `CFArray` returned by `CGWindowListCopyWindowInfo`.
        let ptr = unsafe { list_raw.value_at_index(i) };
        let Some(nn) = NonNull::new(ptr.cast_mut()) else {
            continue;
        };
        // SAFETY: Borrowed element from `CFArray` is a `CFDictionary<CFString, CFType>`.
        let dict: &CFDictionary<CFString, CFType> = unsafe { nn.cast().as_ref() };
        let Some(layer) = dict_i64(dict, "kCGWindowLayer") else {
            continue;
        };
        if layer != STATUS_WINDOW_LAYER {
            continue;
        }
        let Some(bounds) = dict_bounds(dict) else {
            continue;
        };
        if bounds.origin.y > 48.0 || bounds.size.width < 4.0 || bounds.size.height < 4.0 {
            continue;
        }
        let Some(win_id) = dict_i64(dict, "kCGWindowNumber") else {
            continue;
        };
        let pid = dict_i64(dict, "kCGWindowOwnerPID").unwrap_or(0) as i32;
        let owner = dict_str(dict, "kCGWindowOwnerName").unwrap_or_else(|| "Unknown".to_owned());
        let title = dict_str(dict, "kCGWindowName").filter(|s| !s.is_empty());
        items.push(TrayItem {
            id: format!("cg-win-{win_id}"),
            app: owner.clone(),
            name: title.clone().unwrap_or(owner),
            pid,
            title,
            description: None,
            x: bounds.origin.x,
            y: bounds.origin.y,
            width: bounds.size.width,
            height: bounds.size.height,
            icon: None,
        });
    }
    items.sort_by(|a, b| a.x.total_cmp(&b.x));
    let _keep: CFRetained<CFArray> = list_raw;
    TraySnapshot {
        available: true,
        reason: None,
        items,
    }
}

/// Clicks the center of tray item `id` via `CGEvent` with optional modifiers.
pub fn tray_press(id: &str, opts: &TrayPressOptions) -> Result<bool, String> {
    let snap = tray_snapshot();
    let Some(item) = snap.items.iter().find(|it| it.id == id) else {
        return Ok(false);
    };
    let cx = item.x + item.width * 0.5;
    let cy = item.y + item.height * 0.5;
    let pt = CGPoint::new(cx, cy);
    let Some(src) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
        return Err("failed to create CGEventSource".to_owned());
    };
    let (down_ty, up_ty, btn) = match opts.button {
        TrayPressButton::Left => (
            CGEventType::LeftMouseDown,
            CGEventType::LeftMouseUp,
            CGMouseButton::Left,
        ),
        TrayPressButton::Right => (
            CGEventType::RightMouseDown,
            CGEventType::RightMouseUp,
            CGMouseButton::Right,
        ),
    };
    let mut flags = CGEventFlags::empty();
    for m in &opts.modifiers {
        match m.to_ascii_lowercase().as_str() {
            "cmd" | "command" => flags |= CGEventFlags::MaskCommand,
            "ctrl" | "control" => flags |= CGEventFlags::MaskControl,
            "alt" | "option" | "opt" => flags |= CGEventFlags::MaskAlternate,
            "shift" => flags |= CGEventFlags::MaskShift,
            _ => {}
        }
    }
    let Some(ev_down) = CGEvent::new_mouse_event(Some(&src), down_ty, pt, btn) else {
        return Err("failed to create mouse down event".to_owned());
    };
    let Some(ev_up) = CGEvent::new_mouse_event(Some(&src), up_ty, pt, btn) else {
        return Err("failed to create mouse up event".to_owned());
    };
    if !flags.is_empty() {
        CGEvent::set_flags(Some(&ev_down), flags);
        CGEvent::set_flags(Some(&ev_up), flags);
    }
    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&ev_down));
    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&ev_up));
    Ok(true)
}
