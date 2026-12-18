//! Cached macOS SF Symbol provider backed by `gary_macos::symbols::rasterize_sf_symbol`
//! and `rune::ImageCache`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use gary_script::SymbolProvider;
use rune::{Image, ImageCache};

/// Caches rasterized SF Symbols into a shared `rune::ImageCache` keyed by `(name, size_px)`.
pub struct MacSymbolProvider {
    scale: usize,
    cache: ImageCache,
    memo: Mutex<BTreeMap<(String, u32), Image>>,
}

impl MacSymbolProvider {
    #[must_use]
    pub fn new(scale: usize) -> Self {
        Self {
            scale: scale.max(1),
            cache: ImageCache::new(Arc::new(|| {})),
            memo: Mutex::new(BTreeMap::new()),
        }
    }
}

impl SymbolProvider for MacSymbolProvider {
    fn resolve(&self, name: &str, size: f32) -> Option<Image> {
        let key = (name.to_owned(), (size.max(1.0) * 10.0).round() as u32);
        if let Ok(guard) = self.memo.lock()
            && let Some(img) = guard.get(&key)
        {
            return Some(img.clone());
        }
        #[cfg(target_os = "macos")]
        {
            let raster =
                gary_macos::symbols::rasterize_sf_symbol(name, f64::from(size), self.scale)?;
            let img = self.cache.rgba(raster.width, raster.height, raster.rgba);
            if let Ok(mut guard) = self.memo.lock() {
                guard.insert(key, img.clone());
            }
            Some(img)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = key;
            None
        }
    }
}
