//! Bounded cache and background loader for macOS `.app` bundle icons.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use gary_types::{InvariantViolation, Platform, RasterImage, ensure};
use rune::{Image, ImageCache};

/// Logical icon point size matching the launcher row's `18×18` icon slot.
pub const APP_ICON_POINT_SIZE: f64 = 18.0;

/// Retina rasterization scale for cached app icons.
pub const APP_ICON_SCALE: usize = 2;

/// Default maximum number of cached app icon entries (including negative cache misses).
pub const MAX_CACHED_APP_ICONS: usize = 256;

/// Maximum number of rasterized icons flushed per UI wake batch.
pub const ICON_BATCH_SIZE: usize = 8;

/// Bounded FIFO cache converting [`RasterImage`] payloads into GPU-ready [`rune::Image`] handles.
pub struct AppIconCache {
    image_cache: ImageCache,
    entries: BTreeMap<PathBuf, Option<Image>>,
    order: VecDeque<PathBuf>,
    capacity: usize,
}

impl Default for AppIconCache {
    fn default() -> Self {
        Self::new()
    }
}

impl AppIconCache {
    /// Creates a cache bounded to [`MAX_CACHED_APP_ICONS`] entries.
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacity(MAX_CACHED_APP_ICONS)
    }

    /// Creates a cache bounded to `capacity` entries (`0` stores nothing).
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            image_cache: ImageCache::new(Arc::new(|| {})),
            entries: BTreeMap::new(),
            order: VecDeque::new(),
            capacity,
        }
    }

    /// Returns the cached [`Image`] handle for `path`, if loaded and non-missing.
    #[must_use]
    pub fn get(&self, path: &Path) -> Option<&Image> {
        self.entries.get(path).and_then(Option::as_ref)
    }

    /// Returns `true` when `path` is present in the cache (either loaded or negative-cached).
    #[must_use]
    pub fn contains(&self, path: &Path) -> bool {
        self.entries.contains_key(path)
    }

    /// Returns the maximum number of entries stored by this cache.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Returns the total number of cached entries (including negative misses).
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when the cache contains no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Inserts `raster` (or negative-caches `None`) under `path`, evicting the oldest entry
    /// when adding a new key at capacity. Invalid raster byte lengths are stored as `None`.
    pub fn insert_raster(&mut self, path: PathBuf, raster: Option<RasterImage>) {
        if self.capacity == 0 {
            return;
        }
        let image = raster.and_then(|r| {
            let expected = (r.width as usize)
                .checked_mul(r.height as usize)?
                .checked_mul(4)?;
            if r.width == 0 || r.height == 0 || r.rgba.len() != expected {
                return None;
            }
            Some(self.image_cache.rgba(r.width, r.height, r.rgba))
        });

        if let Some(slot) = self.entries.get_mut(&path) {
            *slot = image;
            return;
        }
        while self.entries.len() >= self.capacity {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
        self.order.push_back(path.clone());
        self.entries.insert(path, image);
    }

    /// Verifies structural invariants of the bounded FIFO cache.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.entries.len() == self.order.len() && self.entries.len() <= self.capacity,
            "AppIconCache",
            || {
                format!(
                    "entries={} order={} capacity={}",
                    self.entries.len(),
                    self.order.len(),
                    self.capacity
                )
            },
        )?;
        let mut seen = BTreeSet::new();
        for key in &self.order {
            ensure(seen.insert(key), "AppIconCache", || {
                format!("duplicate key in order queue: {}", key.display())
            })?;
            ensure(self.entries.contains_key(key), "AppIconCache", || {
                format!("order queue key missing from entries: {}", key.display())
            })?;
        }
        Ok(())
    }
}

pub(crate) fn collect_missing_icons<'a>(
    cache: &AppIconCache,
    in_flight: &mut BTreeSet<PathBuf>,
    visible: impl IntoIterator<Item = &'a Path>,
    catalog: impl IntoIterator<Item = &'a Path>,
) -> Vec<PathBuf> {
    let mut queued = Vec::new();
    for path in visible {
        if !cache.contains(path) && in_flight.insert(path.to_path_buf()) {
            queued.push(path.to_path_buf());
        }
    }
    for path in catalog {
        if cache.len() + in_flight.len() >= cache.capacity() {
            break;
        }
        if !cache.contains(path) && in_flight.insert(path.to_path_buf()) {
            queued.push(path.to_path_buf());
        }
    }
    queued
}

pub(crate) struct IconLoader {
    tx: Option<mpsc::Sender<Vec<PathBuf>>>,
    thread: Option<JoinHandle<()>>,
}

impl IconLoader {
    pub(crate) fn spawn<F>(platform: Arc<dyn Platform>, on_batch: F) -> Result<Self, std::io::Error>
    where
        F: Fn(Vec<(PathBuf, Option<RasterImage>)>) + Send + 'static,
    {
        let (tx, rx) = mpsc::channel::<Vec<PathBuf>>();
        let thread = thread::Builder::new()
            .name("gary-launcher-icons".to_owned())
            .spawn(move || {
                while let Ok(paths) = rx.recv() {
                    let mut batch: Vec<(PathBuf, Option<RasterImage>)> =
                        Vec::with_capacity(ICON_BATCH_SIZE);
                    for path in paths {
                        let raster =
                            platform.rasterize_app_icon(&path, APP_ICON_POINT_SIZE, APP_ICON_SCALE);
                        batch.push((path, raster));
                        if batch.len() >= ICON_BATCH_SIZE {
                            on_batch(std::mem::take(&mut batch));
                        }
                    }
                    if !batch.is_empty() {
                        on_batch(batch);
                    }
                }
            })?;
        Ok(Self {
            tx: Some(tx),
            thread: Some(thread),
        })
    }

    pub(crate) fn enqueue(&self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if let Some(tx) = &self.tx {
            drop(tx.send(paths));
        }
    }
}

impl Drop for IconLoader {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_missing_icons_caps_prewarm_allows_visible_and_reloads_evicted() {
        let mut cache = AppIconCache::with_capacity(2);
        let mut in_flight = BTreeSet::new();
        let a = PathBuf::from("/Applications/A.app");
        let b = PathBuf::from("/Applications/B.app");
        let c = PathBuf::from("/Applications/C.app");
        let d = PathBuf::from("/Applications/D.app");

        let prewarm = collect_missing_icons(
            &cache,
            &mut in_flight,
            std::iter::empty(),
            [a.as_path(), b.as_path(), c.as_path()],
        );
        assert_eq!(prewarm, vec![a.clone(), b.clone()]);
        assert_eq!(in_flight.len(), 2);

        let visible_at_cap =
            collect_missing_icons(&cache, &mut in_flight, [d.as_path()], [c.as_path()]);
        assert_eq!(visible_at_cap, vec![d.clone()]);

        for path in [a.clone(), b.clone(), d.clone()] {
            in_flight.remove(&path);
            cache.insert_raster(
                path,
                Some(RasterImage {
                    width: 1,
                    height: 1,
                    rgba: vec![255; 4],
                }),
            );
        }
        assert!(!cache.contains(&a));

        let reloaded =
            collect_missing_icons(&cache, &mut in_flight, [a.as_path()], std::iter::empty());
        assert_eq!(reloaded, vec![a]);
    }
}
