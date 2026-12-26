#![allow(unsafe_code)]

//! Base64 artwork decoding, MIME sniffing, TIFF-to-PNG transcoding, and raw-payload memoization
//! for [`super`] NowPlaying snapshots.

use std::sync::Arc;

use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSData, NSDictionary, NSString};

const NS_BITMAP_IMAGE_FILE_TYPE_PNG: usize = 4;
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
const JPEG_MAGIC: [u8; 3] = [0xFF, 0xD8, 0xFF];

const fn b64_encode_sextet(v: u8) -> u8 {
    let idx = v & 0x3f;
    match idx {
        0..=25 => b'A' + idx,
        26..=51 => b'a' + (idx - 26),
        52..=61 => b'0' + (idx - 52),
        62 => b'+',
        _ => b'/',
    }
}

const fn b64_decode_byte(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn encode_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let (chunks, rem) = bytes.as_chunks::<3>();
    for &[b0, b1, b2] in chunks {
        out.push(char::from(b64_encode_sextet(b0 >> 2)));
        out.push(char::from(b64_encode_sextet(
            ((b0 & 0x03) << 4) | (b1 >> 4),
        )));
        out.push(char::from(b64_encode_sextet(
            ((b1 & 0x0f) << 2) | (b2 >> 6),
        )));
        out.push(char::from(b64_encode_sextet(b2 & 0x3f)));
    }
    match *rem {
        [b0] => {
            out.push(char::from(b64_encode_sextet(b0 >> 2)));
            out.push(char::from(b64_encode_sextet((b0 & 0x03) << 4)));
            out.push('=');
            out.push('=');
        }
        [b0, b1] => {
            out.push(char::from(b64_encode_sextet(b0 >> 2)));
            out.push(char::from(b64_encode_sextet(
                ((b0 & 0x03) << 4) | (b1 >> 4),
            )));
            out.push(char::from(b64_encode_sextet((b1 & 0x0f) << 2)));
            out.push('=');
        }
        _ => {}
    }
    out
}

fn decode_base64_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.is_empty() || bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3 + 2);
    let mut iter = bytes.chunks(4).peekable();
    while let Some(chunk) = iter.next() {
        let is_last = iter.peek().is_none();
        match *chunk {
            [a, b, b'=', b'='] | [a, b] if is_last => {
                let (v0, v1) = (b64_decode_byte(a)?, b64_decode_byte(b)?);
                out.push((v0 << 2) | (v1 >> 4));
            }
            [a, b, c, b'='] | [a, b, c] if is_last => {
                let (v0, v1, v2) = (
                    b64_decode_byte(a)?,
                    b64_decode_byte(b)?,
                    b64_decode_byte(c)?,
                );
                out.push((v0 << 2) | (v1 >> 4));
                out.push((v1 << 4) | (v2 >> 2));
            }
            [a, b, c, d] => {
                let (v0, v1, v2, v3) = (
                    b64_decode_byte(a)?,
                    b64_decode_byte(b)?,
                    b64_decode_byte(c)?,
                    b64_decode_byte(d)?,
                );
                out.push((v0 << 2) | (v1 >> 4));
                out.push((v1 << 4) | (v2 >> 2));
                out.push((v2 << 6) | v3);
            }
            _ => return None,
        }
    }
    Some(out)
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let filtered: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    decode_base64_bytes(&filtered)
}

fn decode_base64_prefix(input: &str) -> Option<Vec<u8>> {
    let prefix: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .take(16)
        .collect();
    let aligned_len = (prefix.len() / 4) * 4;
    (aligned_len >= 4).then(|| decode_base64_bytes(prefix.get(..aligned_len)?))?
}

fn canonical_supported_mime(mime: &str) -> Option<&'static str> {
    let base = mime.split(';').next()?.trim();
    if base.eq_ignore_ascii_case("image/png") {
        Some("image/png")
    } else if base.eq_ignore_ascii_case("image/jpeg") || base.eq_ignore_ascii_case("image/jpg") {
        Some("image/jpeg")
    } else if base.eq_ignore_ascii_case("image/webp") {
        Some("image/webp")
    } else {
        None
    }
}

fn sniff_supported_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&PNG_MAGIC) {
        Some("image/png")
    } else if bytes.starts_with(&JPEG_MAGIC) {
        Some("image/jpeg")
    } else if bytes.get(..4) == Some(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

fn is_tiff_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(b"II*\x00") || bytes.starts_with(b"MM\x00*")
}

fn convert_image_bytes_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.is_empty() {
        return None;
    }
    autoreleasepool(|_| {
        let data = NSData::with_bytes(bytes);
        let cls = AnyClass::get(c"NSBitmapImageRep")?;
        // SAFETY: `[NSBitmapImageRep imageRepWithData:]` is a standard AppKit class method
        // returning an autoreleased `NSBitmapImageRep` or nil for valid `NSData`.
        let rep: Option<Retained<AnyObject>> = unsafe { msg_send![cls, imageRepWithData: &*data] };
        let rep = rep?;
        let empty_props: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::new();
        // SAFETY: `representationUsingType:properties:` takes `NSBitmapImageFileTypePNG` (4)
        // and an immutable empty `NSDictionary`, returning an autoreleased `NSData` or nil.
        let png: Option<Retained<NSData>> = unsafe {
            msg_send![
                &*rep,
                representationUsingType: NS_BITMAP_IMAGE_FILE_TYPE_PNG,
                properties: &*empty_props
            ]
        };
        let png = png?;
        let out = png.to_vec();
        (!out.is_empty()).then_some(out)
    })
}

pub(super) fn normalize_artwork(raw_b64: &str, declared_mime: Option<&str>) -> Option<Arc<str>> {
    if raw_b64.is_empty() {
        return None;
    }
    let prefix = decode_base64_prefix(raw_b64);
    if let Some(mime) = prefix.as_deref().and_then(sniff_supported_mime) {
        return Some(Arc::from(format!("data:{mime};base64,{raw_b64}")));
    }
    if let Some(decoded) = decode_base64(raw_b64)
        && let Some(png_bytes) = convert_image_bytes_to_png(&decoded)
    {
        let png_b64 = encode_base64(&png_bytes);
        return Some(Arc::from(format!("data:image/png;base64,{png_b64}")));
    }
    let is_tiff = prefix.as_deref().is_some_and(is_tiff_magic);
    if !is_tiff && let Some(mime) = declared_mime.and_then(canonical_supported_mime) {
        return Some(Arc::from(format!("data:{mime};base64,{raw_b64}")));
    }
    None
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 14_695_981_039_346_656_037;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(1_099_511_628_211);
    }
    hash
}

#[derive(Default)]
pub(super) struct ArtworkMemo {
    raw_len: usize,
    raw_hash: u64,
    mime: Option<String>,
    normalized: Option<Arc<str>>,
}

impl ArtworkMemo {
    pub(super) fn resolve(&mut self, data: &str, declared_mime: Option<&str>) -> Option<Arc<str>> {
        let hash = fnv1a_64(data.as_bytes());
        if self.raw_len == data.len()
            && self.raw_hash == hash
            && self.mime.as_deref() == declared_mime
        {
            return self.normalized.clone();
        }
        let normalized = normalize_artwork(data, declared_mime);
        self.raw_len = data.len();
        self.raw_hash = hash;
        self.mime = declared_mime.map(str::to_owned);
        self.normalized = normalized.clone();
        normalized
    }
}
