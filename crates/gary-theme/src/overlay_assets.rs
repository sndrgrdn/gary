//! Asset queueing, thumbnail resolution, pre-warm batching, and cache eviction for `gary-theme`.

use std::collections::BTreeSet;
use std::path::Path;

use rune::Pixels;

use crate::asset_loader::{
    BACKDROP_CACHE_CAP, BACKDROP_MAX_SIDE, FLANKING_PREVIEW_MAX_SIDE, PREVIEW_MAX_SIDE,
    PREVIEW_SCALE, backdrop_cache_key, prewarm_plan, theme_backdrop_limits,
    theme_flanking_preview_limits, theme_preview_limits,
};
use crate::catalog::NamedPalette;
use crate::overlay::ThemeOverlayState;
use crate::thumb_worker::{BACKDROP_JPEG_QUALITY, PREVIEW_JPEG_QUALITY, ThumbKey};

impl ThemeOverlayState {
    fn try_retry_stale_thumb(&self, src: &Path, max_side: u32, jpeg_quality: f32) -> bool {
        let key: ThumbKey = (src.to_path_buf(), max_side, true);
        let is_stale = self
            .thumb_worker
            .borrow()
            .resolved_path(&key)
            .is_some_and(|p| p != src && !p.exists());
        if !is_stale || !self.retried_thumbs.borrow_mut().insert(key.clone()) {
            return false;
        }
        let mut worker = self.thumb_worker.borrow_mut();
        let _ = worker.invalidate(&key);
        let _ = worker.resolve_or_queue(src, max_side, Some(jpeg_quality));
        true
    }

    pub(super) fn queue_preview(
        &self,
        palette: &NamedPalette,
        target_width: f32,
        max_side: u32,
    ) -> Option<Pixels> {
        let existing = self.images.borrow().get(&palette.id).cloned();
        let limits = if max_side <= FLANKING_PREVIEW_MAX_SIDE {
            theme_flanking_preview_limits()
        } else {
            theme_preview_limits()
        };
        let target_px = (target_width * PREVIEW_SCALE).min(max_side as f32);

        if let Some((tier, img)) = existing {
            if let Some(err) = img.error() {
                self.images.borrow_mut().remove(&palette.id);
                if let Some(src) = palette.preview.as_deref()
                    && self.try_retry_stale_thumb(src, tier, PREVIEW_JPEG_QUALITY)
                {
                    return None;
                }
                if self.failed_previews.borrow_mut().insert(palette.id.clone()) {
                    eprintln!(
                        "gary-theme: preview decode failed for {}: {err:?}",
                        palette.id
                    );
                }
                return None;
            }
            if tier < max_side && !self.failed_previews.borrow().contains(&palette.id) {
                let pending = self.pending_hi.borrow().get(&palette.id).cloned();
                if let Some(hi) = pending {
                    if hi.error().is_some() {
                        self.pending_hi.borrow_mut().remove(&palette.id);
                        if let Some(src) = palette.preview.as_deref() {
                            let _ = self.try_retry_stale_thumb(src, max_side, PREVIEW_JPEG_QUALITY);
                        }
                    } else {
                        let out = {
                            let px = hi.pixels();
                            let (w, h) = px.size();
                            (w > 0 && h > 0).then(|| px.clone())
                        };
                        if let Some(out) = out {
                            self.pending_hi.borrow_mut().remove(&palette.id);
                            self.images
                                .borrow_mut()
                                .insert(palette.id.clone(), (max_side, hi));
                            return Some(out);
                        }
                    }
                } else if let Some(src) = palette.preview.as_deref()
                    && let Some(path) = self.thumb_worker.borrow_mut().resolve_or_queue(
                        src,
                        max_side,
                        Some(PREVIEW_JPEG_QUALITY),
                    )
                {
                    let hi = self
                        .image_cache
                        .borrow_mut()
                        .file_scaled_with_limits(&path, target_px, 1.0, limits);
                    self.pending_hi.borrow_mut().insert(palette.id.clone(), hi);
                }
            }
            let px = img.pixels();
            let (w, h) = px.size();
            return (w > 0 && h > 0).then(|| px.clone());
        }

        let src = palette.preview.as_deref()?;
        if self.failed_previews.borrow().contains(&palette.id) {
            return None;
        }
        let path = self.thumb_worker.borrow_mut().resolve_or_queue(
            src,
            max_side,
            Some(PREVIEW_JPEG_QUALITY),
        )?;
        let loaded = self
            .image_cache
            .borrow_mut()
            .file_scaled_with_limits(&path, target_px, 1.0, limits);
        self.images
            .borrow_mut()
            .insert(palette.id.clone(), (max_side, loaded.clone()));
        let px = loaded.pixels();
        let (w, h) = px.size();
        (w > 0 && h > 0).then(|| px.clone())
    }

    pub(super) fn queue_backdrop(
        &self,
        palette: &NamedPalette,
        target_width: f32,
    ) -> Option<Pixels> {
        let path = self.backdrop_path_for(palette)?;
        let cache_key = backdrop_cache_key(&palette.id);
        let existing = self.backdrops.borrow().get(&cache_key).cloned();
        let img = if let Some((cached_path, img)) = existing
            && cached_path == path
        {
            img
        } else {
            let req_key = (cache_key.clone(), path.to_path_buf());
            if self.failed_backdrops.borrow().contains(&req_key) {
                return None;
            }
            let target_px = (target_width * PREVIEW_SCALE).min(BACKDROP_MAX_SIDE as f32);
            let thumb_path = self.thumb_worker.borrow_mut().resolve_or_queue(
                path,
                BACKDROP_MAX_SIDE,
                Some(BACKDROP_JPEG_QUALITY),
            )?;
            let loaded = self.image_cache.borrow_mut().file_scaled_with_limits(
                &thumb_path,
                target_px,
                1.0,
                theme_backdrop_limits(),
            );
            self.backdrops
                .borrow_mut()
                .insert(cache_key.clone(), (path.to_path_buf(), loaded.clone()));
            loaded
        };
        if let Some(err) = img.error() {
            self.backdrops.borrow_mut().remove(&cache_key);
            if self.try_retry_stale_thumb(path, BACKDROP_MAX_SIDE, BACKDROP_JPEG_QUALITY) {
                return None;
            }
            let req_key = (cache_key, path.to_path_buf());
            if self.failed_backdrops.borrow_mut().insert(req_key) {
                eprintln!(
                    "gary-theme: backdrop decode failed for {}: {err:?}",
                    palette.id
                );
            }
            return None;
        }
        let px = img.pixels();
        let (w, h) = px.size();
        (w > 0 && h > 0).then(|| px.clone())
    }

    pub(super) fn evict_previews(&self, keep: &BTreeSet<String>, cap: usize) {
        self.pending_hi.borrow_mut().retain(|k, _| keep.contains(k));
        let mut map = self.images.borrow_mut();
        if map.len() > cap {
            map.retain(|k, _| keep.contains(k));
        }
    }

    pub(super) fn evict_backdrops(&self, keep: &BTreeSet<String>) {
        let mut map = self.backdrops.borrow_mut();
        if map.len() <= BACKDROP_CACHE_CAP {
            return;
        }
        let evict_keys: Vec<String> = map
            .keys()
            .filter(|k| !keep.contains(*k))
            .take(map.len() - BACKDROP_CACHE_CAP)
            .cloned()
            .collect();
        for key in evict_keys {
            map.remove(&key);
        }
    }

    pub(super) fn drain_prewarm_batch(&self) {
        if self.prewarm_queue.borrow().is_empty() {
            return;
        }
        let (dw, dh) = self.current_display_size();
        let layout = self.layout(dw, dh);
        let mut queued = 0usize;
        while queued < 4 {
            let Some(id) = self.prewarm_queue.borrow_mut().pop() else {
                break;
            };
            let Some(palette) = self.catalog.iter().find(|p| p.id == id) else {
                continue;
            };
            let before = (self.images.borrow().len(), self.pending_hi.borrow().len());
            let _ = self.queue_preview(palette, layout.expanded_width, FLANKING_PREVIEW_MAX_SIDE);
            let after = (self.images.borrow().len(), self.pending_hi.borrow().len());
            if after.0 > before.0 || after.1 > before.1 {
                queued += 1;
            }
        }
        if queued > 0
            && self.prewarm_queue.borrow().is_empty()
            && !self.thumb_worker.borrow().has_pending()
            && let Some(timer) = &self.close_timer
        {
            timer.schedule_trim();
        }
    }

    pub(super) fn prewarm_assets(&self) {
        let active_id = self.picker.active_id();
        let same_in_progress = !self.prewarm_queue.borrow().is_empty()
            && self.prewarm_active_id.borrow().as_deref() == Some(active_id);
        let (dw, dh) = self.current_display_size();
        let layout = self.layout(dw, dh);
        let (preview_ids, backdrop_ids) = prewarm_plan(&self.catalog, active_id, layout.radius);
        let keep_previews: BTreeSet<String> = preview_ids.iter().cloned().collect();
        if let Some(center_id) = preview_ids.first()
            && let Some(palette) = self.catalog.iter().find(|p| p.id == *center_id)
        {
            let _ = self.queue_preview(palette, layout.expanded_width, PREVIEW_MAX_SIDE);
        }
        if !same_in_progress {
            *self.prewarm_active_id.borrow_mut() = Some(active_id.to_owned());
            let mut q = self.prewarm_queue.borrow_mut();
            q.clear();
            for id in preview_ids.into_iter().skip(1).rev() {
                q.push(id);
            }
            drop(q);
            self.drain_prewarm_batch();
        }
        let max_previews = (layout.radius as usize) * 2 + 3;
        self.evict_previews(&keep_previews, max_previews);
        let mut keep_backdrops = BTreeSet::new();
        for id in backdrop_ids {
            if let Some(palette) = self.catalog.iter().find(|p| p.id == id) {
                keep_backdrops.insert(backdrop_cache_key(&palette.id));
                let _ = self.queue_backdrop(palette, dw);
            }
        }
        self.evict_backdrops(&keep_backdrops);
    }

    pub(super) fn trim_caches_on_hide(&self) {
        self.visible_previews.borrow_mut().clear();
        self.pending_hi.borrow_mut().clear();
        self.prewarm_queue.borrow_mut().clear();
        self.retried_thumbs.borrow_mut().clear();
        let (dw, dh) = self.current_display_size();
        let layout = self.layout(dw, dh);
        let (preview_ids, backdrop_ids) =
            prewarm_plan(&self.catalog, self.picker.active_id(), layout.radius);
        let keep_previews: BTreeSet<String> = preview_ids.into_iter().collect();
        self.images
            .borrow_mut()
            .retain(|k, _| keep_previews.contains(k));
        let keep_backdrops: BTreeSet<String> = backdrop_ids
            .into_iter()
            .map(|id| backdrop_cache_key(&id))
            .collect();
        self.backdrops
            .borrow_mut()
            .retain(|k, _| keep_backdrops.contains(k));
    }
}
