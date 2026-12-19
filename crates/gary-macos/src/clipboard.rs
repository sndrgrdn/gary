#![allow(unsafe_code)]

//! Safe `NSPasteboard` wrapper for metadata snapshots, rich reads (text, PNG/TIFF images, file
//! URLs), and rich writes (plain/concealed text, PNG+TIFF images, file URLs).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_types::{ClipboardContents, ClipboardSnapshot};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, ProtocolObject};
use objc2::{AnyThread, ClassType, msg_send, sel};
use objc2_app_kit::{
    NSImage, NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypePNG, NSPasteboardTypeString,
    NSPasteboardTypeTIFF, NSPasteboardURLReadingFileURLsOnlyKey, NSPasteboardWriting,
};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSNumber, NSString, NSURL};

const CONCEALED_TYPE: &str = "org.nspasteboard.ConcealedType";
const NS_BITMAP_IMAGE_FILE_TYPE_PNG: usize = 4;
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

static CLIP_CACHE: Mutex<Option<ClipboardSnapshot>> = Mutex::new(None);
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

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
    // SAFETY: Verified `respondsToSelector:` for `accessBehavior`, which returns
    // `NSPasteboardAccessBehavior` (`NSInteger`).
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

fn is_png_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= PNG_MAGIC.len() && bytes.starts_with(&PNG_MAGIC)
}

fn clipboard_temp_dir() -> PathBuf {
    #[expect(
        clippy::disallowed_methods,
        reason = "clipboard PNG cache lives in macOS TMPDIR per clipboard contract"
    )]
    std::env::var_os("TMPDIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

fn clipboard_image_path(base_dir: &Path, count: isize) -> PathBuf {
    base_dir
        .join("gary-clipboard")
        .join(format!("clip-{count}.png"))
}

fn save_png_bytes(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Err("refusing to write empty clipboard PNG".to_owned());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create clipboard cache directory: {e}"))?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp = dest.with_extension(format!("png.{pid}.{seq}.tmp"));
    fs::write(&tmp, bytes).map_err(|e| format!("failed to write clipboard PNG: {e}"))?;
    fs::rename(&tmp, dest).map_err(|e| {
        drop(fs::remove_file(&tmp));
        format!("failed to finalize clipboard PNG: {e}")
    })?;
    Ok(())
}

fn nsdata_to_png(data: &NSData) -> Option<Retained<NSData>> {
    let cls = AnyClass::get(c"NSBitmapImageRep")?;
    // SAFETY: `[NSBitmapImageRep imageRepWithData:]` is a standard AppKit class method returning
    // an autoreleased `NSBitmapImageRep` or nil for valid `NSData`.
    let rep: Option<Retained<AnyObject>> = unsafe { msg_send![cls, imageRepWithData: data] };
    let rep = rep?;
    let empty_props: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::new();
    // SAFETY: `representationUsingType:properties:` takes `NSBitmapImageFileTypePNG` (4) and an
    // immutable empty `NSDictionary`, returning an autoreleased `NSData` or nil.
    unsafe {
        msg_send![
            &*rep,
            representationUsingType: NS_BITMAP_IMAGE_FILE_TYPE_PNG,
            properties: &*empty_props
        ]
    }
}

fn read_file_urls(pb: &NSPasteboard) -> Vec<String> {
    let classes = NSArray::from_slice(&[NSURL::class()]);
    // SAFETY: `NSPasteboardURLReadingFileURLsOnlyKey` is an immutable AppKit constant.
    let key = unsafe { NSPasteboardURLReadingFileURLsOnlyKey };
    let yes = NSNumber::numberWithBool(true);
    let yes_obj: &AnyObject = &yes;
    let opts = NSDictionary::from_slices(&[key], &[yes_obj]);
    // SAFETY: `classes` contains `[NSURL.class]` and `opts` sets
    // `NSPasteboardURLReadingFileURLsOnlyKey = @YES` per AppKit contract.
    let Some(objs) = (unsafe { pb.readObjectsForClasses_options(&classes, Some(&opts)) }) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for obj in objs.iter() {
        if let Some(url) = obj.downcast_ref::<NSURL>()
            && url.isFileURL()
            && let Some(path) = url.path()
        {
            let path_str = path.to_string();
            if !path_str.is_empty() {
                files.push(path_str);
            }
        }
    }
    files
}

fn read_and_save_image(pb: &NSPasteboard, count: isize) -> Option<String> {
    // SAFETY: `NSPasteboardTypePNG` and `NSPasteboardTypeTIFF` are immutable AppKit constants.
    let (png_type, tiff_type) = unsafe { (NSPasteboardTypePNG, NSPasteboardTypeTIFF) };
    let png_bytes = if let Some(png_data) = pb.dataForType(png_type) {
        let raw = png_data.to_vec();
        if is_png_bytes(&raw) {
            raw
        } else {
            nsdata_to_png(&png_data)?.to_vec()
        }
    } else {
        let tiff_data = pb.dataForType(tiff_type)?;
        nsdata_to_png(&tiff_data)?.to_vec()
    };
    if png_bytes.is_empty() {
        return None;
    }
    let dest = clipboard_image_path(&clipboard_temp_dir(), count);
    save_png_bytes(&dest, &png_bytes).ok()?;
    Some(dest.to_string_lossy().into_owned())
}

fn validate_image_path(path: &Path) -> Result<&str, String> {
    let Some(path_str) = path.to_str() else {
        return Err(format!("non-UTF-8 image path: {}", path.display()));
    };
    if path_str.is_empty() {
        return Err("clipboard.writeImage requires a non-empty path".to_owned());
    }
    if !path.is_file() {
        return Err(format!("image file not found: {path_str}"));
    }
    Ok(path_str)
}

fn validate_file_paths(paths: &[PathBuf]) -> Result<Vec<&str>, String> {
    if paths.is_empty() {
        return Err("clipboard.writeFiles requires at least one path".to_owned());
    }
    let mut validated = Vec::with_capacity(paths.len());
    for path in paths {
        let Some(path_str) = path.to_str() else {
            return Err(format!("non-UTF-8 file path: {}", path.display()));
        };
        if path_str.is_empty() {
            return Err("clipboard.writeFiles received an empty path".to_owned());
        }
        if !path.exists() {
            return Err(format!("file does not exist: {path_str}"));
        }
        validated.push(path_str);
    }
    Ok(validated)
}

/// Reads the current plain-text string from the general pasteboard (only called on explicit read).
#[must_use]
pub fn read_text() -> Option<String> {
    let pb = NSPasteboard::generalPasteboard();
    // SAFETY: `NSPasteboardTypeString` is an immutable AppKit string constant.
    let string_type = unsafe { NSPasteboardTypeString };
    pb.stringForType(string_type).map(|s| s.to_string())
}

/// Zero-copy pasteboard metadata snapshot cached by `changeCount` without copying clipboard
/// contents or triggering lazy pasteboard promises.
#[must_use]
pub fn clipboard_snapshot() -> ClipboardSnapshot {
    let pb = NSPasteboard::generalPasteboard();
    let count = pb.changeCount();
    if let Ok(guard) = CLIP_CACHE.lock()
        && let Some(ref cached) = *guard
        && cached.count == count
    {
        return cached.clone();
    }
    let types: Vec<String> = pb
        .types()
        .map(|arr| arr.iter().map(|t| t.to_string()).collect())
        .unwrap_or_default();
    let (mut has_text, mut has_image, mut has_files) = classify_pasteboard_types(&types);
    // SAFETY: AppKit pasteboard type constants are immutable static `NSString` references.
    let (string_type, png_type, tiff_type, file_url_type) = unsafe {
        (
            NSPasteboardTypeString,
            NSPasteboardTypePNG,
            NSPasteboardTypeTIFF,
            NSPasteboardTypeFileURL,
        )
    };
    if !has_text {
        let arr = NSArray::from_slice(&[string_type]);
        has_text = pb.availableTypeFromArray(&arr).is_some();
    }
    if !has_image {
        let arr = NSArray::from_slice(&[png_type, tiff_type]);
        has_image = pb.availableTypeFromArray(&arr).is_some();
    }
    if !has_files {
        let arr = NSArray::from_slice(&[file_url_type]);
        has_files = pb.availableTypeFromArray(&arr).is_some();
    }
    let snap = ClipboardSnapshot {
        count,
        has_text,
        types,
        access: read_access_behavior(&pb).to_owned(),
        has_image,
        has_files,
    };
    if let Ok(mut guard) = CLIP_CACHE.lock() {
        *guard = Some(snap.clone());
    }
    snap
}

/// Reads rich contents from the general pasteboard: file URLs, PNG/TIFF image (saved to
/// `$TMPDIR/gary-clipboard/clip-<count>.png` when no files are present), and plain text.
#[must_use]
pub fn read_clipboard() -> ClipboardContents {
    let pb = NSPasteboard::generalPasteboard();
    let count = pb.changeCount();
    let files = read_file_urls(&pb);
    let image = if files.is_empty() {
        read_and_save_image(&pb, count)
    } else {
        None
    };
    // SAFETY: `NSPasteboardTypeString` is an immutable AppKit string constant.
    let string_type = unsafe { NSPasteboardTypeString };
    let text = pb.stringForType(string_type).map(|s| s.to_string());
    ClipboardContents {
        count,
        text,
        image,
        files,
    }
}

/// Replaces the general pasteboard text contents.
pub fn write_text(text: &str) -> bool {
    write_text_concealed(text, false)
}

/// Replaces the general pasteboard text contents, optionally marking the item with
/// `org.nspasteboard.ConcealedType` so clipboard managers ignore sensitive values.
pub fn write_text_concealed(text: &str, concealed: bool) -> bool {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    let ns_text = NSString::from_str(text);
    // SAFETY: `NSPasteboardTypeString` is an immutable AppKit string constant.
    let string_type = unsafe { NSPasteboardTypeString };
    let mut ok = pb.setString_forType(&ns_text, string_type);
    if ok && concealed {
        let concealed_type = NSString::from_str(CONCEALED_TYPE);
        let empty = NSData::new();
        ok = pb.setData_forType(Some(&empty), &concealed_type);
    }
    invalidate_cache();
    ok
}

/// Loads an image from `path`, writes PNG and TIFF representations to the general pasteboard,
/// and returns the new `changeCount`.
pub fn write_image(path: &Path) -> Result<isize, String> {
    let path_str = validate_image_path(path)?;
    let ns_path = NSString::from_str(path_str);
    let img = NSImage::initWithContentsOfFile(NSImage::alloc(), &ns_path)
        .ok_or_else(|| format!("failed to load image: {path_str}"))?;
    let tiff = img
        .TIFFRepresentation()
        .ok_or_else(|| format!("failed to encode TIFF representation: {path_str}"))?;
    let png = nsdata_to_png(&tiff)
        .ok_or_else(|| format!("failed to encode PNG representation: {path_str}"))?;
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    // SAFETY: `NSPasteboardTypePNG` and `NSPasteboardTypeTIFF` are immutable AppKit constants.
    let (png_type, tiff_type) = unsafe { (NSPasteboardTypePNG, NSPasteboardTypeTIFF) };
    let png_ok = pb.setData_forType(Some(&png), png_type);
    let tiff_ok = pb.setData_forType(Some(&tiff), tiff_type);
    invalidate_cache();
    if !png_ok || !tiff_ok {
        return Err("failed to write image representations to pasteboard".to_owned());
    }
    Ok(pb.changeCount())
}

/// Verifies every path exists, writes file `NSURL` objects to the general pasteboard, and
/// returns the new `changeCount`.
pub fn write_files(paths: &[PathBuf]) -> Result<isize, String> {
    let validated = validate_file_paths(paths)?;
    let urls: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = validated
        .into_iter()
        .map(|p| {
            let ns_path = NSString::from_str(p);
            let url = NSURL::fileURLWithPath(&ns_path);
            ProtocolObject::from_retained(url)
        })
        .collect();
    let arr = NSArray::from_retained_slice(&urls);
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    let ok = pb.writeObjects(&arr);
    invalidate_cache();
    if !ok {
        return Err("failed to write file URLs to pasteboard".to_owned());
    }
    Ok(pb.changeCount())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_test_dir(tag: &str) -> PathBuf {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "gary-clipboard-unit-{}-{}-{seq}",
            tag,
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create test dir");
        dir
    }

    #[test]
    fn access_behavior_maps_known_and_unknown_values() {
        assert_eq!(access_behavior_str(0), "default");
        assert_eq!(access_behavior_str(1), "ask");
        assert_eq!(access_behavior_str(2), "always");
        assert_eq!(access_behavior_str(3), "never");
        assert_eq!(access_behavior_str(-1), "default");
        assert_eq!(access_behavior_str(99), "default");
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
            classify_pasteboard_types(&["public.tiff".to_owned()]),
            (false, true, false)
        );
        assert_eq!(
            classify_pasteboard_types(&["public.file-url".to_owned()]),
            (false, false, true)
        );
        assert_eq!(
            classify_pasteboard_types(&[
                "NSStringPboardType".to_owned(),
                "NSTIFFPboardType".to_owned(),
                "NSFilenamesPboardType".to_owned(),
            ]),
            (true, true, true)
        );
        assert_eq!(
            classify_pasteboard_types(&[CONCEALED_TYPE.to_owned(), "public.url".to_owned()]),
            (false, false, false)
        );
    }

    #[test]
    fn png_magic_detection_accepts_png_and_rejects_other_bytes() {
        assert!(is_png_bytes(&PNG_MAGIC));
        let mut with_payload = PNG_MAGIC.to_vec();
        with_payload.extend_from_slice(&[0, 0, 0, 13]);
        assert!(is_png_bytes(&with_payload));
        assert!(!is_png_bytes(&[]));
        assert!(!is_png_bytes(&PNG_MAGIC[..7]));
        assert!(!is_png_bytes(b"II*\x00"));
        assert!(!is_png_bytes(b"MM\x00*"));
    }

    #[test]
    fn clipboard_image_path_matches_expected_layout() {
        let base = Path::new("/tmp/test-root");
        assert_eq!(
            clipboard_image_path(base, 42),
            PathBuf::from("/tmp/test-root/gary-clipboard/clip-42.png")
        );
        assert_eq!(
            clipboard_image_path(base, 0),
            PathBuf::from("/tmp/test-root/gary-clipboard/clip-0.png")
        );
    }

    #[test]
    fn save_png_bytes_creates_dir_and_writes_atomically() {
        let dir = unique_test_dir("save-png");
        let dest = clipboard_image_path(&dir, 7);
        assert!(save_png_bytes(&dest, &[]).is_err());

        let mut payload = PNG_MAGIC.to_vec();
        payload.extend_from_slice(b"test-body");
        save_png_bytes(&dest, &payload).expect("save png");
        assert_eq!(fs::read(&dest).expect("read png"), payload);

        let mut updated = PNG_MAGIC.to_vec();
        updated.extend_from_slice(b"updated-body");
        save_png_bytes(&dest, &updated).expect("overwrite png");
        assert_eq!(fs::read(&dest).expect("read updated png"), updated);

        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn validate_image_path_rejects_missing_empty_and_directories() {
        let dir = unique_test_dir("img-val");
        assert!(validate_image_path(Path::new("")).is_err());
        assert!(validate_image_path(&dir).is_err());
        assert!(validate_image_path(&dir.join("missing.png")).is_err());

        let file = dir.join("sample.png");
        fs::write(&file, PNG_MAGIC).expect("write sample");
        assert_eq!(
            validate_image_path(&file).expect("valid file"),
            file.to_str().expect("utf8")
        );

        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn validate_file_paths_checks_non_empty_and_all_exist() {
        let dir = unique_test_dir("files-val");
        assert!(validate_file_paths(&[]).is_err());
        assert!(validate_file_paths(&[PathBuf::new()]).is_err());

        let f1 = dir.join("a.txt");
        let f2 = dir.join("subdir");
        fs::write(&f1, b"hello").expect("write f1");
        fs::create_dir(&f2).expect("mkdir f2");

        let existing = [f1.clone(), f2.clone()];
        let ok = validate_file_paths(&existing).expect("all exist");
        assert_eq!(ok.len(), 2);

        let missing = dir.join("nope.txt");
        assert!(validate_file_paths(&[f1, missing]).is_err());

        drop(fs::remove_dir_all(&dir));
    }
}
