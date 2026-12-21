#![allow(unsafe_code)]

//! Safe `NSPasteboard` wrapper for metadata snapshots and plain-text clipboard read/write.

use std::sync::Mutex;

use gary_types::ClipboardSnapshot;
use objc2::runtime::Bool;
use objc2::{msg_send, sel};
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::NSString;

static CLIP_CACHE: Mutex<Option<ClipboardSnapshot>> = Mutex::new(None);

fn invalidate_cache() {
    if let Ok(mut guard) = CLIP_CACHE.lock() {
        *guard = None;
    }
}

const fn access_behavior_str(raw: isize) -> &'static str {
    match raw {
        1 => "ask",
        2 => "always",
        3 => "never",
        _ => "default",
    }
}

fn read_access_behavior(pb: &NSPasteboard) -> &'static str {
    // SAFETY: `respondsToSelector:` is a standard `NSObject` introspection selector.
    let responds: Bool = unsafe { msg_send![pb, respondsToSelector: sel!(accessBehavior)] };
    if !responds.as_bool() {
        return "default";
    }
    // SAFETY: Verified `respondsToSelector:` for `accessBehavior`.
    let raw: isize = unsafe { msg_send![pb, accessBehavior] };
    access_behavior_str(raw)
}

fn classify_pasteboard_types(types: &[String]) -> (bool, bool, bool) {
    let mut has_text = false;
    let mut has_image = false;
    let mut has_files = false;
    for t in types {
        match t.as_str() {
            "public.utf8-plain-text" | "NSStringPboardType" => has_text = true,
            "public.png" | "public.tiff" | "NSTIFFPboardType" => has_image = true,
            "public.file-url" | "NSFilenamesPboardType" => has_files = true,
            _ => {}
        }
    }
    (has_text, has_image, has_files)
}

/// Reads the current plain-text string from the general pasteboard.
#[must_use]
pub fn read_text() -> Option<String> {
    let pb = NSPasteboard::generalPasteboard();
    // SAFETY: `NSPasteboardTypeString` is an immutable AppKit string constant.
    let string_type = unsafe { NSPasteboardTypeString };
    pb.stringForType(string_type).map(|s| s.to_string())
}

/// Samples lightweight pasteboard metadata, caching on `changeCount`.
#[must_use]
pub fn clipboard_snapshot() -> ClipboardSnapshot {
    let pb = NSPasteboard::generalPasteboard();
    let count = pb.changeCount();
    let access = read_access_behavior(&pb).to_owned();
    if let Ok(guard) = CLIP_CACHE.lock()
        && let Some(cached) = guard.as_ref()
        && cached.count == count
        && cached.access == access
    {
        return cached.clone();
    }
    let types: Vec<String> = pb
        .types()
        .map(|arr| arr.iter().map(|s| s.to_string()).collect())
        .unwrap_or_default();
    let (has_text, has_image, has_files) = classify_pasteboard_types(&types);
    let snap = ClipboardSnapshot {
        count,
        types,
        has_text,
        has_image,
        has_files,
        access,
    };
    if let Ok(mut guard) = CLIP_CACHE.lock() {
        *guard = Some(snap.clone());
    }
    snap
}

/// Replaces the general pasteboard text contents.
pub fn write_text(text: &str) -> bool {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    let ns_text = NSString::from_str(text);
    // SAFETY: `NSPasteboardTypeString` is an immutable AppKit string constant.
    let string_type = unsafe { NSPasteboardTypeString };
    let ok = pb.setString_forType(&ns_text, string_type);
    invalidate_cache();
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_behavior_maps_known_and_unknown_values() {
        assert_eq!(access_behavior_str(0), "default");
        assert_eq!(access_behavior_str(1), "ask");
        assert_eq!(access_behavior_str(2), "always");
        assert_eq!(access_behavior_str(3), "never");
        assert_eq!(access_behavior_str(-1), "default");
    }

    #[test]
    fn classify_pasteboard_types_detects_text_image_and_files() {
        assert_eq!(classify_pasteboard_types(&[]), (false, false, false));
        assert_eq!(
            classify_pasteboard_types(&["public.utf8-plain-text".to_owned()]),
            (true, false, false)
        );
        assert_eq!(
            classify_pasteboard_types(&["public.png".to_owned()]),
            (false, true, false)
        );
        assert_eq!(
            classify_pasteboard_types(&["public.file-url".to_owned()]),
            (false, false, true)
        );
    }
}
