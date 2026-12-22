//! Image decode limits, pre-warm planner, and coalesced fade-out timer for `gary-theme`.

use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gary_types::Platform;
use rune::{ImageLimits, OverlayHandle};

use crate::catalog::NamedPalette;
use crate::layout::visible_slots;
use crate::overlay::ThemeOverlayState;
use crate::state::ThemePickerEvent;

/// Maximum decoded pixel side for the centered cover-flow preview card (`relative == 0`).
pub const PREVIEW_MAX_SIDE: u32 = 1024;
/// Maximum decoded pixel side for flanking cover-flow preview cards (`|relative| >= 1`).
pub const FLANKING_PREVIEW_MAX_SIDE: u32 = 512;
const PREVIEW_MAX_PIXELS: u64 = (PREVIEW_MAX_SIDE as u64) * (PREVIEW_MAX_SIDE as u64);
const PREVIEW_MAX_ALLOC_BYTES: u64 = 8 * 1024 * 1024;
const FLANKING_MAX_PIXELS: u64 =
    (FLANKING_PREVIEW_MAX_SIDE as u64) * (FLANKING_PREVIEW_MAX_SIDE as u64);
const FLANKING_MAX_ALLOC_BYTES: u64 = 2 * 1024 * 1024;
const PREVIEW_MAX_SOURCE_SIDE: u32 = 4096;
const PREVIEW_MAX_SOURCE_PIXELS: u64 = 4096 * 4096;
const PREVIEW_MAX_SOURCE_ALLOC_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const PREVIEW_SCALE: f32 = 2.0;

/// Maximum decoded pixel side for full-display virtual wallpaper backdrops.
pub const BACKDROP_MAX_SIDE: u32 = 1536;
const BACKDROP_MAX_PIXELS: u64 = (BACKDROP_MAX_SIDE as u64) * (BACKDROP_MAX_SIDE as u64);
const BACKDROP_MAX_ALLOC_BYTES: u64 = 12 * 1024 * 1024;
const BACKDROP_MAX_SOURCE_SIDE: u32 = 8192;
const BACKDROP_MAX_SOURCE_PIXELS: u64 = 8192 * 8192;
const BACKDROP_MAX_SOURCE_ALLOC_BYTES: u64 = 256 * 1024 * 1024;

/// Maximum cached virtual wallpaper backdrops (active + 1 neighbor).
pub const BACKDROP_CACHE_CAP: usize = 2;

/// Duration of the fade-out spring before hiding the overlay window.
pub const FADE_OUT_MS: u64 = 220;
/// Delay before running `Platform::trim_memory` after hiding or draining prewarm uploads.
pub const TRIM_DELAY_MS: u64 = 600;

/// Decode limits for cover-flow theme previews (mip-free, GPU-only, `<= 1024px`).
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
        .with_mips(false)
        .with_gpu_only(true)
}

/// Decode limits for flanking cover-flow theme previews (mip-free, GPU-only, `<= 512px`).
#[must_use]
pub const fn theme_flanking_preview_limits() -> ImageLimits {
    ImageLimits::new()
        .with_max_side(FLANKING_PREVIEW_MAX_SIDE)
        .with_max_pixels(FLANKING_MAX_PIXELS)
        .with_max_alloc(FLANKING_MAX_ALLOC_BYTES)
        .with_max_source_side(PREVIEW_MAX_SOURCE_SIDE)
        .with_max_source_pixels(PREVIEW_MAX_SOURCE_PIXELS)
        .with_max_source_alloc(PREVIEW_MAX_SOURCE_ALLOC_BYTES)
        .with_first_frame_only(true)
        .with_mips(false)
        .with_gpu_only(true)
}

/// Decode limits for full-display virtual wallpaper backdrops (mip-free, GPU-only, `<= 1536px`).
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
        .with_mips(false)
        .with_gpu_only(true)
}

pub(crate) fn backdrop_cache_key(id: &str) -> String {
    format!("backdrop:{id}")
}

/// Computes the nearest-first `(preview_ids, backdrop_ids)` to pre-warm before `Open`.
///
/// Excludes outer edge slots (`|relative| == radius`) whose opacity is `0.0`.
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
    slots.retain(|s| s.relative.abs() < radius);
    slots.sort_by_key(|s| s.relative.abs());
    let mut previews = Vec::with_capacity(slots.len());
    for slot in slots {
        if let Some(palette) = catalog.get(slot.match_index)
            && !previews.iter().any(|id| id == &palette.id)
        {
            previews.push(palette.id.clone());
        }
    }
    let backdrops = vec![catalog[selected].id.clone()];
    (previews, backdrops)
}

struct CloseTimerState {
    pending: Option<(u64, Instant)>,
    trim_due: Option<Instant>,
    shutdown: bool,
}

enum TimerEvent {
    Close(u64),
    Trim,
}

pub(crate) struct CloseTimer {
    shared: Arc<(Mutex<CloseTimerState>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl CloseTimer {
    pub(crate) fn spawn(
        handle_slot: Arc<OnceLock<OverlayHandle<ThemeOverlayState>>>,
        platform: Arc<dyn Platform>,
    ) -> Option<Self> {
        let shared = Arc::new((
            Mutex::new(CloseTimerState {
                pending: None,
                trim_due: None,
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
                            let next_due = match (st.pending.map(|(_, d)| d), st.trim_due) {
                                (Some(a), Some(b)) => Some(a.min(b)),
                                (a, b) => a.or(b),
                            };
                            let Some(due) = next_due else {
                                st = match cv.wait(st) {
                                    Ok(s) => s,
                                    Err(_) => return,
                                };
                                continue;
                            };
                            #[expect(
                                clippy::disallowed_methods,
                                reason = "live OS timer waiting for fade-out or deferred trim"
                            )]
                            let now = Instant::now();
                            if let Some((token, close_due)) = st.pending
                                && now >= close_due
                            {
                                st.pending = None;
                                break TimerEvent::Close(token);
                            }
                            if let Some(trim_due) = st.trim_due
                                && now >= trim_due
                            {
                                st.trim_due = None;
                                break TimerEvent::Trim;
                            }
                            st = match cv.wait_timeout(st, due.saturating_duration_since(now)) {
                                Ok((s, _)) => s,
                                Err(_) => return,
                            };
                        }
                    };
                    match fired {
                        TimerEvent::Close(token) => {
                            if let Some(h) = handle_slot.get() {
                                h.update(move |state, tx| {
                                    state.dispatch(ThemePickerEvent::CloseFinished { token }, tx);
                                    tx.instant();
                                });
                            }
                        }
                        TimerEvent::Trim => {
                            platform.trim_memory();
                        }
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

    #[expect(
        clippy::disallowed_methods,
        reason = "live OS timer scheduling coalesced deferred malloc pressure relief"
    )]
    pub(crate) fn schedule_trim(&self) {
        let (lock, cv) = &*self.shared;
        let guard = lock.lock();
        if let Ok(mut st) = guard {
            st.trim_due = Some(Instant::now() + Duration::from_millis(TRIM_DELAY_MS));
            cv.notify_one();
        }
    }

    pub(crate) fn cancel(&self) {
        let (lock, cv) = &*self.shared;
        let guard = lock.lock();
        if let Ok(mut st) = guard {
            st.pending = None;
            st.trim_due = None;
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
            st.trim_due = None;
            cv.notify_one();
        }
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
    }
}
