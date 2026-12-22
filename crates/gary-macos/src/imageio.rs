#![allow(unsafe_code)]

//! Direct macOS `ImageIO.framework` thumbnail decoder and atomic JPEG/PNG writer.
//!
//! Uses `CGImageSourceCreateThumbnailAtIndex` to decode directly to the target bounding box
//! without materializing a full-resolution bitmap (`NSImage` + `CGBitmapContext`).

use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};

use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject};
use objc2_core_foundation::{CFBoolean, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSString, NSURL};

static NEXT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    static kCGImageSourceCreateThumbnailFromImageAlways: *const c_void;
    static kCGImageSourceThumbnailMaxPixelSize: *const c_void;
    static kCGImageSourceCreateThumbnailWithTransform: *const c_void;
    static kCGImageSourceShouldCacheImmediately: *const c_void;
    static kCGImageDestinationLossyCompressionQuality: *const c_void;

    fn CGImageSourceCreateWithURL(url: *const c_void, options: *const c_void) -> *mut c_void;
    fn CGImageSourceCreateThumbnailAtIndex(
        isrc: *mut c_void,
        index: usize,
        options: *const c_void,
    ) -> *mut CGImage;
    fn CGImageDestinationCreateWithData(
        data: *mut c_void,
        uti: *const c_void,
        count: usize,
        options: *const c_void,
    ) -> *mut c_void;
    fn CGImageDestinationAddImage(
        idst: *mut c_void,
        image: *const CGImage,
        properties: *const c_void,
    );
    fn CGImageDestinationFinalize(idst: *mut c_void) -> bool;
}

fn new_mutable_dict() -> Option<Retained<AnyObject>> {
    let cls = AnyClass::get(c"NSMutableDictionary")?;
    // SAFETY: Standard `+new` allocation of `NSMutableDictionary`.
    unsafe { msg_send![cls, new] }
}

fn dict_set_raw(dict: &AnyObject, key: *const c_void, val: *const c_void) {
    if key.is_null() || val.is_null() {
        return;
    }
    // SAFETY: `dict` is a mutable `NSMutableDictionary`, `key` is a static `CFStringRef`, and
    // `val` is a live toll-free-bridged `CFTypeRef` retained by the dictionary on insert.
    unsafe {
        let _: () = msg_send![dict, setObject: val, forKey: key];
    }
}

/// Decodes `path` directly into a downscaled `CGImage` whose longest side is `<= max_side_px`.
#[must_use]
pub fn decode_thumbnail_cgimage(path: &Path, max_side_px: u32) -> Option<CFRetained<CGImage>> {
    if max_side_px == 0 {
        return None;
    }
    autoreleasepool(|_| {
        let ns_path = NSString::from_str(&path.to_string_lossy());
        let url = NSURL::fileURLWithPath(&ns_path);
        // SAFETY: `NSURL` is toll-free bridged to `CFURLRef`; returns `+1` retained `CGImageSourceRef`.
        let src_raw = unsafe {
            CGImageSourceCreateWithURL(Retained::as_ptr(&url).cast::<c_void>(), std::ptr::null())
        };
        let src_nn = NonNull::new(src_raw)?;
        // SAFETY: Immediately adopts `+1` retained `CGImageSourceRef` into `CFRetained<CFType>`.
        let _src: CFRetained<CFType> = unsafe { CFRetained::from_raw(src_nn.cast()) };

        let opts = new_mutable_dict()?;
        let cf_true = CFBoolean::new(true);
        let max_px = CFNumber::new_i32(max_side_px.min(i32::MAX as u32) as i32);
        // SAFETY: Static ImageIO dictionary key constants and live toll-free-bridged CF values.
        unsafe {
            dict_set_raw(
                &opts,
                kCGImageSourceCreateThumbnailFromImageAlways,
                std::ptr::from_ref(cf_true).cast(),
            );
            dict_set_raw(
                &opts,
                kCGImageSourceCreateThumbnailWithTransform,
                std::ptr::from_ref(cf_true).cast(),
            );
            dict_set_raw(
                &opts,
                kCGImageSourceShouldCacheImmediately,
                std::ptr::from_ref(cf_true).cast(),
            );
            dict_set_raw(
                &opts,
                kCGImageSourceThumbnailMaxPixelSize,
                CFRetained::as_ptr(&max_px).as_ptr().cast(),
            );
        }

        // SAFETY: Valid `CGImageSourceRef` and `CFDictionaryRef` options; returns `+1` `CGImageRef`.
        let img_raw = unsafe {
            CGImageSourceCreateThumbnailAtIndex(
                src_nn.as_ptr(),
                0,
                Retained::as_ptr(&opts).cast::<c_void>(),
            )
        };
        let img_nn = NonNull::new(img_raw)?;
        // SAFETY: Immediately adopts `+1` retained `CGImageRef` into `CFRetained<CGImage>`.
        Some(unsafe { CFRetained::from_raw(img_nn) })
    })
}

fn encode_cgimage(image: &CGImage, jpeg_quality: Option<f32>) -> Option<Vec<u8>> {
    autoreleasepool(|_| {
        let data_cls = AnyClass::get(c"NSMutableData")?;
        // SAFETY: Standard `+new` allocation of `NSMutableData` (toll-free bridged to `CFMutableDataRef`).
        let data: Option<Retained<AnyObject>> = unsafe { msg_send![data_cls, new] };
        let data = data?;
        let uti = CFString::from_str(if jpeg_quality.is_some() {
            "public.jpeg"
        } else {
            "public.png"
        });
        // SAFETY: Valid `CFMutableDataRef` and UTI `CFStringRef`; returns `+1` `CGImageDestinationRef`.
        let dst_raw = unsafe {
            CGImageDestinationCreateWithData(
                Retained::as_ptr(&data).cast_mut().cast::<c_void>(),
                CFRetained::as_ptr(&uti).as_ptr().cast(),
                1,
                std::ptr::null(),
            )
        };
        let dst_nn = NonNull::new(dst_raw)?;
        // SAFETY: Immediately adopts `+1` retained `CGImageDestinationRef` into `CFRetained<CFType>`.
        let _dst: CFRetained<CFType> = unsafe { CFRetained::from_raw(dst_nn.cast()) };

        let props = jpeg_quality.and_then(|q| {
            let dict = new_mutable_dict()?;
            let quality = CFNumber::new_f32(q.clamp(0.0, 1.0));
            // SAFETY: Static ImageIO constant key and live `CFNumberRef` value.
            unsafe {
                dict_set_raw(
                    &dict,
                    kCGImageDestinationLossyCompressionQuality,
                    CFRetained::as_ptr(&quality).as_ptr().cast(),
                );
            }
            Some(dict)
        });
        let props_ptr = props
            .as_ref()
            .map_or(std::ptr::null(), |d| Retained::as_ptr(d).cast::<c_void>());
        // SAFETY: Valid destination, live `CGImageRef`, and optional `CFDictionaryRef`.
        unsafe {
            CGImageDestinationAddImage(dst_nn.as_ptr(), image, props_ptr);
        }
        // SAFETY: Finalizes the image destination into `data`.
        let ok = unsafe { CGImageDestinationFinalize(dst_nn.as_ptr()) };
        if !ok {
            return None;
        }
        // SAFETY: Read-only `bytes` and `length` on live `NSMutableData`.
        let (ptr, len): (*const u8, usize) =
            unsafe { (msg_send![&*data, bytes], msg_send![&*data, length]) };
        if ptr.is_null() || len == 0 {
            return None;
        }
        // SAFETY: `ptr` is valid for `len` bytes while `data` is alive in this scope.
        Some(unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec())
    })
}

fn write_bytes_atomic(dest: &Path, bytes: &[u8]) -> bool {
    let Some(parent) = dest.parent() else {
        return false;
    };
    if fs::create_dir_all(parent).is_err() {
        return false;
    }
    let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = dest
        .file_name()
        .map_or_else(|| "thumb".to_owned(), |n| n.to_string_lossy().into_owned());
    let tmp = parent.join(format!(".{file_name}.tmp-{}-{seq}", std::process::id()));
    let open = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&tmp);
    let Ok(mut file) = open else {
        return false;
    };
    if file.write_all(bytes).is_err() || file.flush().is_err() {
        drop(file);
        drop(fs::remove_file(&tmp));
        return false;
    }
    drop(file);
    if fs::rename(&tmp, dest).is_err() {
        drop(fs::remove_file(&tmp));
        return false;
    }
    true
}

/// Decodes `src` directly to `<= max_side_px` via ImageIO and writes a JPEG (when
/// `jpeg_quality` is `Some(q)`) or PNG thumbnail atomically to `dest`.
#[must_use]
pub fn write_thumbnail_file(
    src: &Path,
    dest: &Path,
    max_side_px: u32,
    jpeg_quality: Option<f32>,
) -> bool {
    let Some(image) = decode_thumbnail_cgimage(src, max_side_px) else {
        return false;
    };
    let Some(encoded) = encode_cgimage(&image, jpeg_quality) else {
        return false;
    };
    write_bytes_atomic(dest, &encoded)
}

/// Encodes straight-alpha RGBA8 pixels into PNG bytes via CoreGraphics + ImageIO.
#[must_use]
pub fn encode_rgba_png(rgba: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGImageAlphaInfo,
    };

    let w = width as usize;
    let h = height as usize;
    let bpr = w.checked_mul(4)?;
    let expected = bpr.checked_mul(h)?;
    if w == 0 || h == 0 || rgba.len() < expected {
        return None;
    }
    let mut owned = rgba.get(..expected)?.to_vec();
    let cs = CGColorSpace::new_device_rgb()?;
    // SAFETY: `owned` holds `bpr * h` bytes matching `w x h` RGBA8888 premultiplied/straight layout.
    let ctx = unsafe {
        CGBitmapContextCreate(
            owned.as_mut_ptr().cast::<c_void>(),
            w,
            h,
            8,
            bpr,
            Some(&cs),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
    }?;
    let image = CGBitmapContextCreateImage(Some(&ctx))?;
    encode_cgimage(&image, None)
}

/// Encodes straight-alpha RGBA8 pixels as PNG and writes them atomically to `dest`.
pub fn save_rgba_png(dest: &Path, rgba: &[u8], width: u32, height: u32) -> Result<(), String> {
    let bytes =
        encode_rgba_png(rgba, width, height).ok_or_else(|| "failed to encode PNG".to_owned())?;
    if write_bytes_atomic(dest, &bytes) {
        Ok(())
    } else {
        Err(format!("failed to write {}", dest.display()))
    }
}
