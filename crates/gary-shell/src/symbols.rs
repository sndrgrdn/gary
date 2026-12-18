//! Zero-allocation-hit cached symbol provider backed by `gary_types::Platform` and `rune::ImageCache`.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use gary_script::SymbolProvider;
use gary_types::Platform;
use rune::{Image, ImageCache};

/// Caches rasterized vector symbols into a shared `rune::ImageCache` keyed by `name` and quantized size.
///
/// Cache hits acquire only a shared read lock and perform zero heap allocations.
pub struct PlatformSymbolProvider {
    platform: Arc<dyn Platform>,
    scale: usize,
    cache: ImageCache,
    memo: RwLock<HashMap<String, Vec<(u32, Image)>>>,
}

impl PlatformSymbolProvider {
    #[must_use]
    pub fn new(platform: Arc<dyn Platform>, scale: usize) -> Self {
        Self {
            platform,
            scale: scale.max(1),
            cache: ImageCache::new(Arc::new(|| {})),
            memo: RwLock::new(HashMap::new()),
        }
    }
}

impl SymbolProvider for PlatformSymbolProvider {
    fn resolve(&self, name: &str, size: f32) -> Option<Image> {
        let size_key = (size.max(1.0) * 10.0).round() as u32;
        if let Ok(guard) = self.memo.read()
            && let Some(entries) = guard.get(name)
            && let Some((_, img)) = entries.iter().find(|(k, _)| *k == size_key)
        {
            return Some(img.clone());
        }

        let raster = self
            .platform
            .rasterize_symbol(name, f64::from(size), self.scale)?;
        let img = self.cache.rgba(raster.width, raster.height, raster.rgba);
        if let Ok(mut guard) = self.memo.write() {
            let entries = guard.entry(name.to_owned()).or_default();
            if !entries.iter().any(|(k, _)| *k == size_key) {
                entries.push((size_key, img.clone()));
            }
        }
        Some(img)
    }
}
