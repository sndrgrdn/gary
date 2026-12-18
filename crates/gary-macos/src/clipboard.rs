#![allow(unsafe_code)]

//! Safe, zero-copy-snapshot `NSPasteboard` wrapper (`changeCount` + `availableTypeFromArray`).

use std::sync::Mutex;

use gary_types::ClipboardSnapshot;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::{NSArray, NSString};

static CLIP_CACHE: Mutex<Option<(isize, bool)>> = Mutex::new(None);

/// Reads the current plain-text string from the general pasteboard (only called on explicit read).
#[must_use]
pub fn read_text() -> Option<String> {
    let pb = NSPasteboard::generalPasteboard();
    // SAFETY: `NSPasteboardTypeString` is an immutable AppKit string constant.
    let string_type = unsafe { NSPasteboardTypeString };
    pb.stringForType(string_type).map(|s| s.to_string())
}

/// Returns the monotonic pasteboard change counter.
#[must_use]
pub fn change_count() -> isize {
    NSPasteboard::generalPasteboard().changeCount()
}

/// Zero-copy pasteboard snapshot: caches `(changeCount, has_text)` and checks `availableTypeFromArray`
/// without copying clipboard contents or triggering lazy pasteboard promises.
#[must_use]
pub fn clipboard_snapshot() -> ClipboardSnapshot {
    let pb = NSPasteboard::generalPasteboard();
    let count = pb.changeCount();
    if let Ok(guard) = CLIP_CACHE.lock()
        && let Some((cached_count, has_text)) = *guard
        && cached_count == count
    {
        return ClipboardSnapshot { count, has_text };
    }
    // SAFETY: `NSPasteboardTypeString` is an immutable AppKit string constant.
    let string_type = unsafe { NSPasteboardTypeString };
    let types = NSArray::from_slice(&[string_type]);
    let has_text = pb.availableTypeFromArray(&types).is_some();
    if let Ok(mut guard) = CLIP_CACHE.lock() {
        *guard = Some((count, has_text));
    }
    ClipboardSnapshot { count, has_text }
}

/// Replaces the general pasteboard text contents.
pub fn write_text(text: &str) -> bool {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    let ns_text = NSString::from_str(text);
    // SAFETY: `NSPasteboardTypeString` is an immutable AppKit string constant.
    let string_type = unsafe { NSPasteboardTypeString };
    let ok = pb.setString_forType(&ns_text, string_type);
    if let Ok(mut guard) = CLIP_CACHE.lock() {
        *guard = Some((pb.changeCount(), ok));
    }
    ok
}
