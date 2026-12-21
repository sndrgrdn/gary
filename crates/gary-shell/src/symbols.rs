//! Zero-allocation-hit, bounded cached symbol provider backed by `gary_types::Platform` and `rune::ImageCache`.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};

use gary_types::Platform;
use rune::{Image, ImageCache};

const MAX_CACHED_SYMBOLS: usize = 512;

#[derive(Default)]
struct MemoCache {
    entries: HashMap<String, Vec<(u32, Image)>>,
    order: VecDeque<(String, u32)>,
}

/// Caches rasterized vector symbols into a shared `rune::ImageCache` keyed by `name` and quantized size.
///
/// Cache hits acquire only a shared read lock and perform zero heap allocations.
pub struct PlatformSymbolProvider {
    platform: Arc<dyn Platform>,
    scale: usize,
    cache: ImageCache,
    memo: RwLock<MemoCache>,
    count: AtomicUsize,
}

impl PlatformSymbolProvider {
    #[must_use]
    pub fn new(platform: Arc<dyn Platform>, scale: usize) -> Self {
        Self {
            platform,
            scale: scale.max(1),
            cache: ImageCache::new(Arc::new(|| {})),
            memo: RwLock::new(MemoCache::default()),
            count: AtomicUsize::new(0),
        }
    }

    #[must_use]
    pub fn cached_count(&self) -> usize {
        self.count.load(Ordering::Relaxed)
    }

    /// Resolves a vector symbol name and logical point size to a cached Rune [`Image`].
    #[must_use]
    pub fn resolve(&self, name: &str, size: f32) -> Option<Image> {
        if name.is_empty() || !size.is_finite() || size <= 0.0 || size > 1024.0 {
            return None;
        }
        let clamped = size.max(1.0);
        let size_key = (clamped * 10.0).round() as u32;
        let hit = {
            let guard = self.memo.read();
            guard.ok().and_then(|g| {
                g.entries
                    .get(name)?
                    .iter()
                    .find(|(k, _)| *k == size_key)
                    .map(|(_, img)| img.clone())
            })
        };
        if let Some(img) = hit {
            return Some(img);
        }

        let raster = self
            .platform
            .rasterize_symbol(name, f64::from(clamped), self.scale)?;
        let img = self.cache.rgba(raster.width, raster.height, raster.rgba);
        self.insert_bounded(name, size_key, img.clone());
        Some(img)
    }

    fn insert_bounded(&self, name: &str, size_key: u32, img: Image) {
        let owned_name = name.to_owned();
        let mut evicted_images: Vec<Image> = Vec::new();
        let mut evicted_entries: Vec<(String, Vec<(u32, Image)>)> = Vec::new();
        let mut evicted_names: Vec<String> = Vec::new();
        let Ok(mut guard) = self.memo.write() else {
            return;
        };
        if guard
            .entries
            .get(name)
            .is_some_and(|entries| entries.iter().any(|(k, _)| *k == size_key))
        {
            return;
        }
        while self.count.load(Ordering::Relaxed) >= MAX_CACHED_SYMBOLS {
            let Some((old_name, old_size)) = guard.order.pop_front() else {
                break;
            };
            let (removed, is_empty) = if let Some(entries) = guard.entries.get_mut(&old_name) {
                let removed = if let Some(pos) = entries.iter().position(|(k, _)| *k == old_size) {
                    evicted_images.push(entries.remove(pos).1);
                    true
                } else {
                    false
                };
                (removed, entries.is_empty())
            } else {
                (false, false)
            };
            if is_empty && let Some(entry) = guard.entries.remove_entry(&old_name) {
                evicted_entries.push(entry);
            }
            evicted_names.push(old_name);
            if removed {
                self.count.fetch_sub(1, Ordering::Relaxed);
            }
        }
        if let Some(entries) = guard.entries.get_mut(name) {
            entries.push((size_key, img));
        } else {
            guard
                .entries
                .insert(owned_name.clone(), vec![(size_key, img)]);
        }
        guard.order.push_back((owned_name, size_key));
        self.count.fetch_add(1, Ordering::Relaxed);
        drop(guard);
        drop((evicted_images, evicted_entries, evicted_names));
    }
}
