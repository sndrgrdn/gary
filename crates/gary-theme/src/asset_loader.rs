//! Background asset loader, decode limits, pre-warm planner, and coalesced fade-out timer.

use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rune::{ImageLimits, OverlayHandle};

use crate::catalog::NamedPalette;
use crate::layout::visible_slots;
use crate::overlay::ThemeOverlayState;
use crate::state::ThemePickerEvent;

/// Maximum decoded pixel side for cover-flow theme preview cards.
pub const PREVIEW_MAX_SIDE: u32 = 1536;
const PREVIEW_MAX_PIXELS: u64 = (PREVIEW_MAX_SIDE as u64) * (PREVIEW_MAX_SIDE as u64);
const PREVIEW_MAX_ALLOC_BYTES: u64 = 16 * 1024 * 1024;
const PREVIEW_MAX_SOURCE_SIDE: u32 = 4096;
const PREVIEW_MAX_SOURCE_PIXELS: u64 = 4096 * 4096;
const PREVIEW_MAX_SOURCE_ALLOC_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const PREVIEW_SCALE: f32 = 2.0;

/// Maximum decoded pixel side for full-display virtual wallpaper backdrops.
pub const BACKDROP_MAX_SIDE: u32 = 2048;
const BACKDROP_MAX_PIXELS: u64 = (BACKDROP_MAX_SIDE as u64) * (BACKDROP_MAX_SIDE as u64);
const BACKDROP_MAX_ALLOC_BYTES: u64 = 20 * 1024 * 1024;
const BACKDROP_MAX_SOURCE_SIDE: u32 = 8192;
const BACKDROP_MAX_SOURCE_PIXELS: u64 = 8192 * 8192;
const BACKDROP_MAX_SOURCE_ALLOC_BYTES: u64 = 256 * 1024 * 1024;
pub(crate) const BACKDROP_CACHE_CAP: usize = 12;

/// Duration of the fade-out spring before hiding the overlay window.
pub const FADE_OUT_MS: u64 = 220;

/// Decode limits for cover-flow theme previews (retina sources downscaled to `<= 1536px`).
#[must_use]
pub const fn theme_preview_limits() -> ImageLimits {
    ImageLimits::new()
        .with_max_side(PREVIEW_MAX_SIDE)
        .with_max_pixels(PREVIEW_MAX_PIXELS)
        .with_max_alloc(PREVIEW_MAX_ALLOC_BYTES)
        .with_max_source_side(PREVIEW_MAX_SOURCE_SIDE)
        .with_max_source_pixels(PREVIEW_MAX_SOURCE_PIXELS)
        .with_max_source_alloc(PREVIEW_MAX_SOURCE_ALLOC_BYTES)
        .with_first_frame_only(true)
}

/// Decode limits for full-display virtual wallpaper backdrops (up to `8K` sources scaled to `<= 2048px`).
#[must_use]
pub const fn theme_backdrop_limits() -> ImageLimits {
    ImageLimits::new()
        .with_max_side(BACKDROP_MAX_SIDE)
        .with_max_pixels(BACKDROP_MAX_PIXELS)
        .with_max_alloc(BACKDROP_MAX_ALLOC_BYTES)
        .with_max_source_side(BACKDROP_MAX_SOURCE_SIDE)
        .with_max_source_pixels(BACKDROP_MAX_SOURCE_PIXELS)
        .with_max_source_alloc(BACKDROP_MAX_SOURCE_ALLOC_BYTES)
        .with_first_frame_only(true)
}

pub(crate) fn backdrop_cache_key(id: &str) -> String {
    format!("backdrop:{id}")
}

/// Computes the nearest-first `(preview_ids, backdrop_ids)` to pre-warm before `Open`.
#[must_use]
pub fn prewarm_plan(
    catalog: &[NamedPalette],
    active_id: &str,
    radius: i32,
) -> (Vec<String>, Vec<String>) {
    if catalog.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let selected = catalog.iter().position(|p| p.id == active_id).unwrap_or(0);
    let mut slots = visible_slots(catalog.len(), selected, radius);
    slots.sort_by_key(|s| s.relative.abs());
    let mut previews = Vec::with_capacity(slots.len());
    for slot in slots {
        if let Some(palette) = catalog.get(slot.match_index)
            && !previews.iter().any(|id| id == &palette.id)
        {
            previews.push(palette.id.clone());
        }
    }
    let len = catalog.len();
    let mut backdrops = Vec::with_capacity(3.min(len));
    backdrops.push(catalog[selected].id.clone());
    if len > 1 {
        let next = (selected + 1) % len;
        backdrops.push(catalog[next].id.clone());
        let prev = (selected + len - 1) % len;
        if prev != next {
            backdrops.push(catalog[prev].id.clone());
        }
    }
    (previews, backdrops)
}

pub(crate) enum AssetKind {
    Preview,
    Backdrop,
}

pub(crate) struct AssetRequest {
    pub(crate) kind: AssetKind,
    pub(crate) id: String,
    pub(crate) path: std::path::PathBuf,
    pub(crate) target_width: f32,
}

pub(crate) struct AssetLoader {
    tx: Option<mpsc::Sender<AssetRequest>>,
    thread: Option<JoinHandle<()>>,
}

impl AssetLoader {
    pub(crate) fn spawn(
        handle_slot: Arc<OnceLock<OverlayHandle<ThemeOverlayState>>>,
    ) -> Option<Self> {
        let (tx, rx) = mpsc::channel::<AssetRequest>();
        let thread = thread::Builder::new()
            .name("gary-theme-previews".to_owned())
            .spawn(move || {
                while let Ok(req) = rx.recv() {
                    let bytes = std::fs::read(&req.path).ok();
                    let Some(handle) = handle_slot.get() else {
                        continue;
                    };
                    let limits = match req.kind {
                        AssetKind::Preview => theme_preview_limits(),
                        AssetKind::Backdrop => theme_backdrop_limits(),
                    };
                    let max_side = match req.kind {
                        AssetKind::Preview => PREVIEW_MAX_SIDE,
                        AssetKind::Backdrop => BACKDROP_MAX_SIDE,
                    };
                    handle.update(move |state, tx| {
                        let target_px = (req.target_width * PREVIEW_SCALE).min(max_side as f32);
                        state.finish_asset_read(
                            req.kind, req.id, req.path, bytes, target_px, limits,
                        );
                        tx.instant();
                    });
                }
            })
            .ok()?;
        Some(Self {
            tx: Some(tx),
            thread: Some(thread),
        })
    }

    pub(crate) fn request(&self, req: AssetRequest) -> bool {
        self.tx.as_ref().is_some_and(|tx| tx.send(req).is_ok())
    }
}

impl Drop for AssetLoader {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
    }
}

struct CloseTimerState {
    pending: Option<(u64, Instant)>,
    shutdown: bool,
}

pub(crate) struct CloseTimer {
    shared: Arc<(Mutex<CloseTimerState>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl CloseTimer {
    pub(crate) fn spawn(
        handle_slot: Arc<OnceLock<OverlayHandle<ThemeOverlayState>>>,
    ) -> Option<Self> {
        let shared = Arc::new((
            Mutex::new(CloseTimerState {
                pending: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let worker_shared = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("gary-theme-close".to_owned())
            .spawn(move || {
                let (lock, cv) = &*worker_shared;
                loop {
                    let fired = {
                        let guard = lock.lock();
                        let Ok(mut st) = guard else {
                            return;
                        };
                        loop {
                            if st.shutdown {
                                return;
                            }
                            let Some((token, due)) = st.pending else {
                                st = match cv.wait(st) {
                                    Ok(s) => s,
                                    Err(_) => return,
                                };
                                continue;
                            };
                            #[expect(
                                clippy::disallowed_methods,
                                reason = "live OS timer waiting for 220ms fade-out completion"
                            )]
                            let now = Instant::now();
                            if now >= due {
                                st.pending = None;
                                break token;
                            }
                            st = match cv.wait_timeout(st, due - now) {
                                Ok((s, _)) => s,
                                Err(_) => return,
                            };
                        }
                    };
                    if let Some(h) = handle_slot.get() {
                        h.update(move |state, tx| {
                            state.dispatch(ThemePickerEvent::CloseFinished { token: fired }, tx);
                            tx.instant();
                        });
                    }
                }
            })
            .ok()?;
        Some(Self {
            shared,
            thread: Some(thread),
        })
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "live OS timer scheduling 220ms fade-out completion"
    )]
    pub(crate) fn schedule(&self, token: u64) {
        let (lock, cv) = &*self.shared;
        let guard = lock.lock();
        if let Ok(mut st) = guard {
            st.pending = Some((token, Instant::now() + Duration::from_millis(FADE_OUT_MS)));
            cv.notify_one();
        }
    }

    pub(crate) fn cancel(&self) {
        let (lock, cv) = &*self.shared;
        let guard = lock.lock();
        if let Ok(mut st) = guard {
            st.pending = None;
            cv.notify_one();
        }
    }
}

impl Drop for CloseTimer {
    fn drop(&mut self) {
        let (lock, cv) = &*self.shared;
        let guard = lock.lock();
        if let Ok(mut st) = guard {
            st.shutdown = true;
            st.pending = None;
            cv.notify_one();
        }
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
    }
}
