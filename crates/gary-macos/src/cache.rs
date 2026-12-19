//! Short-lived monotonic TTL cache shared by macOS platform snapshot readers.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

struct CacheInner<T> {
    entry: Option<(Instant, Arc<T>)>,
    refreshing: bool,
    generation: u64,
}

pub(crate) struct TtlCache<T> {
    ttl: Duration,
    inner: Mutex<CacheInner<T>>,
    changed: Condvar,
}

struct RefreshGuard<'a, T> {
    inner: &'a Mutex<CacheInner<T>>,
    changed: &'a Condvar,
    armed: bool,
}

impl<T> Drop for RefreshGuard<'_, T> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut inner = lock_unpoisoned(self.inner);
        inner.refreshing = false;
        self.changed.notify_all();
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

impl<T> TtlCache<T> {
    pub const fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            inner: Mutex::new(CacheInner {
                entry: None,
                refreshing: false,
                generation: 0,
            }),
            changed: Condvar::new(),
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "macOS platform adapter caches OS snapshot reads against monotonic TTL"
    )]
    pub fn get_or_refresh(&self, f: impl FnOnce() -> T) -> Arc<T> {
        let mut inner = lock_unpoisoned(&self.inner);
        loop {
            let now = Instant::now();
            if let Some((at, ref value)) = inner.entry
                && now.duration_since(at) < self.ttl
            {
                return Arc::clone(value);
            }
            if inner.refreshing {
                inner = match self.changed.wait(inner) {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                continue;
            }
            inner.refreshing = true;
            let generation = inner.generation;
            drop(inner);

            let mut guard = RefreshGuard {
                inner: &self.inner,
                changed: &self.changed,
                armed: true,
            };
            let fresh = Arc::new(f());
            let mut inner = lock_unpoisoned(&self.inner);
            inner.refreshing = false;
            if inner.generation == generation {
                inner.entry = Some((Instant::now(), Arc::clone(&fresh)));
            }
            self.changed.notify_all();
            guard.armed = false;
            return fresh;
        }
    }

    pub fn invalidate(&self) {
        let mut inner = lock_unpoisoned(&self.inner);
        inner.entry = None;
        inner.generation = inner.generation.wrapping_add(1);
        self.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "TTL cache unit test exercises a bounded refresh delay"
    )]
    fn single_flight_coalesces_concurrent_misses_and_stamps_after_refresh() {
        let cache = Arc::new(TtlCache::new(Duration::from_millis(20)));
        let calls = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(3));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let cache = Arc::clone(&cache);
                let calls = Arc::clone(&calls);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    let value = cache.get_or_refresh(|| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(30));
                        7u32
                    });
                    *value
                })
            })
            .collect();
        barrier.wait();
        for handle in handles {
            assert_eq!(handle.join().expect("refresh thread joins"), 7);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let cached = cache.get_or_refresh(|| {
            calls.fetch_add(1, Ordering::SeqCst);
            9u32
        });
        assert_eq!(*cached, 7);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn invalidate_forces_refresh() {
        let cache = TtlCache::new(Duration::from_secs(60));
        let calls = AtomicUsize::new(0);
        assert_eq!(
            *cache.get_or_refresh(|| {
                calls.fetch_add(1, Ordering::SeqCst);
                1
            }),
            1
        );
        cache.invalidate();
        assert_eq!(
            *cache.get_or_refresh(|| {
                calls.fetch_add(1, Ordering::SeqCst);
                2
            }),
            2
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}
