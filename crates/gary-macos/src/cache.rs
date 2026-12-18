//! Short-lived monotonic TTL cache shared by macOS platform snapshot readers.

use std::sync::Mutex;
use std::time::{Duration, Instant};

pub(crate) struct TtlCache<T> {
    ttl: Duration,
    slot: Mutex<Option<(Instant, T)>>,
}

impl<T: Clone> TtlCache<T> {
    pub const fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            slot: Mutex::new(None),
        }
    }

    pub fn get_or_refresh(&self, f: impl FnOnce() -> T) -> T {
        #[expect(
            clippy::disallowed_methods,
            reason = "macOS platform adapter caches OS snapshot reads against monotonic TTL"
        )]
        let now = Instant::now();
        if let Ok(guard) = self.slot.lock()
            && let Some((at, ref snap)) = *guard
            && now.duration_since(at) < self.ttl
        {
            return snap.clone();
        }
        let snap = f();
        if let Ok(mut guard) = self.slot.lock() {
            *guard = Some((now, snap.clone()));
        }
        snap
    }

    pub fn invalidate(&self) {
        if let Ok(mut guard) = self.slot.lock() {
            *guard = None;
        }
    }
}
