//! Background single-worker thumbnail resolver backing `gary-theme`'s on-disk cache.
//!
//! Runs `Platform::cached_thumbnail_path` sequentially (`1`-at-a-time) off the main thread so
//! large source PNG/WebP files never spike memory simultaneously, and returns `src` directly
//! when the platform provides no thumbnail cache (keeping `gary-tear` hermetic).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use gary_types::Platform;
use rune::OverlayHandle;

use crate::overlay::ThemeOverlayState;

/// JPEG compression quality used for opaque cached virtual wallpaper backdrops.
pub(crate) const BACKDROP_JPEG_QUALITY: f32 = 0.90;
const STARTUP_STAGGER: Duration = Duration::from_millis(2000);

/// `(source_path, max_side_px, is_jpeg)` key identifying a cached thumbnail request.
pub(crate) type ThumbKey = (PathBuf, u32, bool);

struct ThumbJob {
    key: ThumbKey,
    jpeg_quality: Option<f32>,
}

pub(crate) struct ThumbWorker {
    resolved: BTreeMap<ThumbKey, PathBuf>,
    pending: BTreeSet<ThumbKey>,
    tx: Option<Sender<ThumbJob>>,
    thread: Option<JoinHandle<()>>,
}

impl ThumbWorker {
    pub(crate) fn spawn(
        platform: Arc<dyn Platform>,
        handle_slot: Arc<OnceLock<OverlayHandle<ThemeOverlayState>>>,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<ThumbJob>();
        let thread = thread::Builder::new()
            .name("gary-theme-thumbs".to_owned())
            .spawn(move || {
                // Stagger startup prewarm so it does not overlap initial wallpaper restore.
                let first = match rx.recv_timeout(STARTUP_STAGGER) {
                    Ok(job) => Some(job),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                if let Some(job) = first {
                    process_job(&platform, &handle_slot, job);
                }
                while let Ok(job) = rx.recv() {
                    process_job(&platform, &handle_slot, job);
                }
            })
            .ok();
        let tx = thread.is_some().then_some(tx);
        Self {
            resolved: BTreeMap::new(),
            pending: BTreeSet::new(),
            tx,
            thread,
        }
    }

    pub(crate) fn resolve_or_queue(
        &mut self,
        src: &Path,
        max_side: u32,
        jpeg_quality: Option<f32>,
    ) -> Option<PathBuf> {
        let key: ThumbKey = (src.to_path_buf(), max_side, jpeg_quality.is_some());
        if let Some(path) = self.resolved.get(&key) {
            return Some(path.clone());
        }
        if self.pending.contains(&key) {
            return None;
        }
        if let Some(ref tx) = self.tx {
            let job = ThumbJob {
                key: key.clone(),
                jpeg_quality,
            };
            if tx.send(job).is_ok() {
                self.pending.insert(key);
                return None;
            }
        }
        // Fallback when worker could not be spawned.
        let fallback = src.to_path_buf();
        self.resolved.insert(key, fallback.clone());
        Some(fallback)
    }

    pub(crate) fn record_ready(&mut self, key: ThumbKey, path: PathBuf) {
        self.pending.remove(&key);
        self.resolved.insert(key, path);
    }

    pub(crate) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }
}

impl Drop for ThumbWorker {
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
    }
}

fn process_job(
    platform: &Arc<dyn Platform>,
    handle_slot: &Arc<OnceLock<OverlayHandle<ThemeOverlayState>>>,
    job: ThumbJob,
) {
    let (src, max_side, _) = &job.key;
    let resolved = platform
        .cached_thumbnail_path(src, *max_side, job.jpeg_quality)
        .unwrap_or_else(|| src.clone());
    if let Some(h) = handle_slot.get() {
        h.update(move |state, tx| {
            state.on_thumb_ready(job.key, resolved);
            if state.is_visible() {
                tx.instant();
            }
        });
    }
}
