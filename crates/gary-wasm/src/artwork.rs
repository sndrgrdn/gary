//! Bounded, non-blocking base64 data-URL artwork decoder backed by [`rune::ImageCache`].

use std::collections::BTreeMap;
use std::sync::Arc;

use gary_types::{InvariantViolation, ensure};
use rune::{Image, ImageCache, ImageLimits, Pixels};

const ARTWORK_MEMO_LIMIT: usize = 16;
pub(crate) const MAX_DATA_URL_BYTES: usize = 4 * 1024 * 1024;
const ARTWORK_TARGET_PT: f32 = 256.0;
const ARTWORK_TARGET_SCALE: f32 = 2.0;
const ARTWORK_MAX_SIDE_PX: u32 = 512;
const ARTWORK_MAX_SOURCE_SIDE_PX: u32 = 4096;
const ARTWORK_MAX_ALLOC_BYTES: u64 = 8 * 1024 * 1024;
const ARTWORK_MAX_SOURCE_ALLOC_BYTES: u64 = 32 * 1024 * 1024;

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let (chunks, remainder) = bytes.as_chunks::<8>();
    for &word in chunks {
        hash ^= u64::from_le_bytes(word);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    for &byte in remainder {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let cap = (input.len() / 4).saturating_mul(3);
    let mut out = Vec::with_capacity(cap);
    let mut quartet = [0u8; 4];
    let mut qlen = 0usize;
    let mut expected_pads: Option<u8> = None;
    let mut seen_pads = 0u8;

    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if let Some(need) = expected_pads {
            if b == b'=' && seen_pads < need {
                seen_pads += 1;
                continue;
            }
            return None;
        }
        if b == b'=' {
            match qlen {
                2 => {
                    expected_pads = Some(2);
                    seen_pads = 1;
                }
                3 => {
                    expected_pads = Some(1);
                    seen_pads = 1;
                }
                _ => return None,
            }
            continue;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        quartet[qlen] = val;
        qlen += 1;
        if qlen == 4 {
            let v = (u32::from(quartet[0]) << 18)
                | (u32::from(quartet[1]) << 12)
                | (u32::from(quartet[2]) << 6)
                | u32::from(quartet[3]);
            out.push(((v >> 16) & 0xff) as u8);
            out.push(((v >> 8) & 0xff) as u8);
            out.push((v & 0xff) as u8);
            qlen = 0;
        }
    }

    if let Some(need) = expected_pads
        && seen_pads != need
    {
        return None;
    }

    match qlen {
        0 => Some(out),
        1 => None,
        2 => {
            let v = (u32::from(quartet[0]) << 6) | u32::from(quartet[1]);
            out.push(((v >> 4) & 0xff) as u8);
            Some(out)
        }
        3 => {
            let v = (u32::from(quartet[0]) << 12)
                | (u32::from(quartet[1]) << 6)
                | u32::from(quartet[2]);
            out.push(((v >> 10) & 0xff) as u8);
            out.push(((v >> 2) & 0xff) as u8);
            Some(out)
        }
        _ => None,
    }
}

fn decode_data_url(src: &str) -> Option<Vec<u8>> {
    if src.len() > MAX_DATA_URL_BYTES {
        return None;
    }
    let rest = src.strip_prefix("data:")?;
    let (_, b64) = rest.split_once(";base64,")?;
    decode_base64(b64)
}

fn artwork_limits() -> ImageLimits {
    ImageLimits::new()
        .with_max_side(ARTWORK_MAX_SIDE_PX)
        .with_max_source_side(ARTWORK_MAX_SOURCE_SIDE_PX)
        .with_max_source_alloc(ARTWORK_MAX_SOURCE_ALLOC_BYTES)
        .with_max_alloc(ARTWORK_MAX_ALLOC_BYTES)
        .with_first_frame_only(true)
}

/// Decodes and caches `data:<mime>;base64,...` album artwork asynchronously through Rune.
pub struct ArtworkCache {
    cache: ImageCache,
    memo: BTreeMap<(u64, usize), Image>,
}

impl ArtworkCache {
    /// Creates an artwork cache whose decode-completion callback invokes `wake`.
    #[must_use]
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            cache: ImageCache::new(wake),
            memo: BTreeMap::new(),
        }
    }

    /// Returns decoded pixels for `data_url` once ready, or `None` while decoding or invalid.
    pub fn resolve(&mut self, data_url: &str) -> Option<Pixels> {
        if data_url.is_empty() || data_url.len() > MAX_DATA_URL_BYTES {
            return None;
        }
        let key = (hash_bytes(data_url.as_bytes()), data_url.len());
        let img = if let Some(existing) = self.memo.get(&key) {
            existing.clone()
        } else {
            let bytes = decode_data_url(data_url)?;
            let loaded = self.cache.load_scaled_with_limits(
                bytes,
                ARTWORK_TARGET_PT,
                ARTWORK_TARGET_SCALE,
                artwork_limits(),
            );
            if self.memo.len() >= ARTWORK_MEMO_LIMIT {
                self.memo.clear();
            }
            self.memo.insert(key, loaded.clone());
            loaded
        };
        let pixels = img.pixels();
        let (w, h) = pixels.size();
        (w > 0 && h > 0).then(|| pixels.clone())
    }

    /// Verifies artwork cache bounds and decoded image size invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.memo.len() <= ARTWORK_MEMO_LIMIT,
            "ArtworkCache",
            || format!("memo len {} > {ARTWORK_MEMO_LIMIT}", self.memo.len()),
        )?;
        for (&(_, byte_len), img) in &self.memo {
            ensure(
                byte_len > 0 && byte_len <= MAX_DATA_URL_BYTES,
                "ArtworkCache",
                || format!("memo byte_len {byte_len} outside 1..={MAX_DATA_URL_BYTES}"),
            )?;
            let (w, h) = img.pixels().size();
            ensure(
                w <= ARTWORK_MAX_SIDE_PX && h <= ARTWORK_MAX_SIDE_PX,
                "ArtworkCache",
                || format!("decoded artwork {w}x{h} exceeds {ARTWORK_MAX_SIDE_PX}"),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    fn encode_base64(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for chunk in bytes.chunks(3) {
            let b0 = u32::from(chunk[0]);
            let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
            let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
            let v = (b0 << 16) | (b1 << 8) | b2;
            out.push(char::from(TABLE[((v >> 18) & 0x3f) as usize]));
            out.push(char::from(TABLE[((v >> 12) & 0x3f) as usize]));
            if chunk.len() > 1 {
                out.push(char::from(TABLE[((v >> 6) & 0x3f) as usize]));
            } else {
                out.push('=');
            }
            if chunk.len() > 2 {
                out.push(char::from(TABLE[(v & 0x3f) as usize]));
            } else {
                out.push('=');
            }
        }
        out
    }

    #[test]
    fn decodes_base64_data_urls_and_rejects_invalid_inputs() {
        assert_eq!(
            decode_data_url("data:image/png;base64,SGVsbG8=").as_deref(),
            Some(b"Hello".as_slice())
        );
        assert_eq!(
            decode_data_url("data:image/png;base64,TQ== \n").as_deref(),
            Some(b"M".as_slice())
        );
        assert!(decode_data_url("https://example.com/art.png").is_none());
        assert!(decode_data_url("data:image/png;base64,***").is_none());
        assert!(decode_data_url("data:image/png;base64,SGVsbG8=garbage").is_none());
        assert!(decode_data_url("data:image/png;base64,SGVsbG8=A").is_none());
        assert!(decode_data_url("data:image/png;base64,TQ=").is_none());
        assert!(decode_data_url("data:image/png;base64,=").is_none());
        assert!(decode_data_url("data:image/png;base64,A").is_none());

        let oversized = format!("data:image/png;base64,{}", "A".repeat(MAX_DATA_URL_BYTES));
        assert!(decode_data_url(&oversized).is_none());

        let mut cache = ArtworkCache::new(Arc::new(|| {}));
        assert!(cache.resolve("").is_none());
        assert!(cache.resolve("not-a-data-url").is_none());
        assert!(cache.resolve(&oversized).is_none());
        assert!(cache.check_invariants().is_ok());
    }

    #[tear_pbt::test]
    fn base64_roundtrip_and_trailing_garbage_rejection() {
        let g = gens::tuple((
            gens::vec(gens::u8_range(0..=255), 0..=48),
            gens::constant_from(["", "A", "!", "=", "=="]),
        ));
        property(g, |_cx, (raw, suffix)| {
            let encoded = encode_base64(&raw);
            prop_assert_eq!(decode_base64(&encoded).as_deref(), Some(raw.as_slice()));

            let url = format!("data:image/png;base64,{encoded}");
            prop_assert_eq!(decode_data_url(&url).as_deref(), Some(raw.as_slice()));

            if !suffix.is_empty() && encoded.contains('=') {
                let poisoned = format!("{encoded}{suffix}");
                prop_assert!(
                    decode_base64(&poisoned).is_none(),
                    "expected trailing garbage after '=' to be rejected: {poisoned}"
                );
            }
        })
        .check();
    }
}
