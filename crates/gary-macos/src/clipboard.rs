#![allow(unsafe_code)]

//! Safe `NSPasteboard` string read/write wrapper (only invoked at runtime by `@gary/clipboard`).

use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::NSString;

/// Reads the current plain-text string from the general pasteboard.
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
    let pb = NSPasteboard::generalPasteboard();
    pb.changeCount()
}

/// Replaces the general pasteboard text contents.
pub fn write_text(text: &str) -> bool {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    let ns_text = NSString::from_str(text);
    // SAFETY: `NSPasteboardTypeString` is an immutable AppKit string constant.
    let string_type = unsafe { NSPasteboardTypeString };
    pb.setString_forType(&ns_text, string_type)
}
