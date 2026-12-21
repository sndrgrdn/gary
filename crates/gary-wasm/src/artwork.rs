//! Bounded, non-blocking base64 data-URL artwork decoder backed by [`rune::ImageCache`].

use std::collections::BTreeMap;
use std::sync::Arc;

use rune::{Image, ImageCache, Pixels};

const ARTWORK_MEMO_LIMIT: usize = 16;

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b if b.is_ascii_whitespace() => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

fn decode_data_url(src: &str) -> Option<Vec<u8>> {
    let rest = src.strip_prefix("data:")?;
    let (_, b64) = rest.split_once(";base64,")?;
    decode_base64(b64)
}

/// Decodes and caches `data:<mime>;base64,...` album artwork asynchronously through Rune.
pub struct ArtworkCache {
    cache: ImageCache,
    memo: BTreeMap<u64, Image>,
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
        if data_url.is_empty() {
            return None;
        }
        let key = hash_bytes(data_url.as_bytes());
        let img = if let Some(existing) = self.memo.get(&key) {
            existing.clone()
        } else {
            let bytes = decode_data_url(data_url)?;
            let loaded = self.cache.load(bytes);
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_base64_data_urls_and_rejects_invalid_inputs() {
        assert_eq!(
            decode_data_url("data:image/png;base64,SGVsbG8=").as_deref(),
            Some(b"Hello".as_slice())
        );
        assert!(decode_data_url("https://example.com/art.png").is_none());
        assert!(decode_data_url("data:image/png;base64,***").is_none());
        let mut cache = ArtworkCache::new(Arc::new(|| {}));
        assert!(cache.resolve("").is_none());
        assert!(cache.resolve("not-a-data-url").is_none());
    }
}
