//! Short-lived monotonic TTL cache shared by macOS platform snapshot readers.

use std::convert::Infallible;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use gary_types::InvariantViolation;

enum CacheSlot<T> {
    Empty,
    Cached {
        at: Duration,
        generation: u64,
        value: Arc<T>,
    },
    Refreshing {
        started_generation: u64,
    },
}

struct CacheInner<T> {
    slot: CacheSlot<T>,
    generation: u64,
    #[cfg(test)]
    waiters: usize,
}

/// Clock-injected single-flight TTL cache core supporting infallible and fallible refreshes.
pub struct TtlCacheCore<T> {
    ttl: Duration,
    inner: Mutex<CacheInner<T>>,
    changed: Condvar,
    #[cfg(test)]
    waiter_joined: Condvar,
}

/// Monotonic-clock TTL cache wrapping [`TtlCacheCore`].
pub(crate) struct TtlCache<T> {
    origin: OnceLock<Instant>,
    core: TtlCacheCore<T>,
}

struct RefreshGuard<'a, T> {
    inner: &'a Mutex<CacheInner<T>>,
    changed: &'a Condvar,
    started_generation: u64,
    armed: bool,
}

impl<T> Drop for RefreshGuard<'_, T> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut inner = lock_unpoisoned(self.inner);
        if matches!(
            inner.slot,
            CacheSlot::Refreshing { started_generation }
                if started_generation == self.started_generation
        ) {
            inner.slot = CacheSlot::Empty;
        }
        self.changed.notify_all();
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

impl<T> TtlCacheCore<T> {
    /// Creates an empty cache core with the given monotonic `ttl`.
    #[must_use]
    pub const fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            inner: Mutex::new(CacheInner {
                slot: CacheSlot::Empty,
                generation: 0,
                #[cfg(test)]
                waiters: 0,
            }),
            changed: Condvar::new(),
            #[cfg(test)]
            waiter_joined: Condvar::new(),
        }
    }

    #[cfg(test)]
    fn wait_for_waiters(&self, expected: usize) {
        let mut inner = lock_unpoisoned(&self.inner);
        while inner.waiters < expected {
            inner = match self.waiter_joined.wait(inner) {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
    }

    /// Checks internal state invariants (unpoisoned lock, zero-TTL emptiness, generation alignment).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| InvariantViolation::new("TtlCacheCore", "state lock poisoned"))?;
        match &inner.slot {
            CacheSlot::Empty => Ok(()),
            CacheSlot::Cached { generation, .. } => {
                if self.ttl.is_zero() {
                    return Err(InvariantViolation::new(
                        "TtlCacheCore",
                        "zero-TTL cache must not retain a cached entry",
                    ));
                }
                if *generation != inner.generation {
                    return Err(InvariantViolation::new(
                        "TtlCacheCore",
                        format!(
                            "cached entry generation {generation} disagrees with current generation {}",
                            inner.generation
                        ),
                    ));
                }
                Ok(())
            }
            CacheSlot::Refreshing { started_generation } => {
                if *started_generation > inner.generation {
                    return Err(InvariantViolation::new(
                        "TtlCacheCore",
                        format!(
                            "in-flight refresh generation {started_generation} exceeds current generation {}",
                            inner.generation
                        ),
                    ));
                }
                Ok(())
            }
        }
    }

    /// Returns a cached value if still fresh at `now()`, or coalesces a single fallible refresh.
    ///
    /// `Err` results are never cached; invalidation during refresh prevents stale write-back.
    pub fn try_get_or_refresh_with_clock<E>(
        &self,
        mut now: impl FnMut() -> Duration,
        f: impl FnOnce() -> Result<T, E>,
    ) -> Result<Arc<T>, E> {
        let mut inner = lock_unpoisoned(&self.inner);
        let started_generation = loop {
            match &inner.slot {
                CacheSlot::Cached {
                    at,
                    generation,
                    value,
                } if *generation == inner.generation
                    && now().checked_sub(*at).is_some_and(|age| age < self.ttl) =>
                {
                    return Ok(Arc::clone(value));
                }
                CacheSlot::Refreshing { .. } => {
                    #[cfg(test)]
                    {
                        inner.waiters += 1;
                        self.waiter_joined.notify_all();
                    }
                    inner = match self.changed.wait(inner) {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    #[cfg(test)]
                    {
                        inner.waiters -= 1;
                    }
                }
                CacheSlot::Empty | CacheSlot::Cached { .. } => {
                    let started_generation = inner.generation;
                    inner.slot = CacheSlot::Refreshing { started_generation };
                    break started_generation;
                }
            }
        };
        drop(inner);

        let mut guard = RefreshGuard {
            inner: &self.inner,
            changed: &self.changed,
            started_generation,
            armed: true,
        };
        let result = f().map(Arc::new);
        let stamped_at = if result.is_ok() { Some(now()) } else { None };
        let mut inner = lock_unpoisoned(&self.inner);
        match (&result, stamped_at) {
            (Ok(fresh), Some(at))
                if inner.generation == started_generation && !self.ttl.is_zero() =>
            {
                inner.slot = CacheSlot::Cached {
                    at,
                    generation: started_generation,
                    value: Arc::clone(fresh),
                };
            }
            _ => {
                inner.slot = CacheSlot::Empty;
            }
        }
        self.changed.notify_all();
        guard.armed = false;
        result
    }

    /// Convenience wrapper over [`Self::try_get_or_refresh_with_clock`] at a fixed timestamp `now`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn try_get_or_refresh_at<E>(
        &self,
        now: Duration,
        f: impl FnOnce() -> Result<T, E>,
    ) -> Result<Arc<T>, E> {
        self.try_get_or_refresh_with_clock(|| now, f)
    }

    /// Infallible variant of [`Self::try_get_or_refresh_with_clock`].
    pub fn get_or_refresh_with_clock(
        &self,
        now: impl FnMut() -> Duration,
        f: impl FnOnce() -> T,
    ) -> Arc<T> {
        match self.try_get_or_refresh_with_clock::<Infallible>(now, || Ok(f())) {
            Ok(value) => value,
            Err(never) => match never {},
        }
    }

    /// Convenience wrapper over [`Self::get_or_refresh_with_clock`] at a fixed timestamp `now`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn get_or_refresh_at(&self, now: Duration, f: impl FnOnce() -> T) -> Arc<T> {
        self.get_or_refresh_with_clock(|| now, f)
    }

    /// Clears any cached value and bumps the generation so any in-flight refresh will not write back.
    pub fn invalidate(&self) {
        let mut inner = lock_unpoisoned(&self.inner);
        inner.generation = inner.generation.wrapping_add(1);
        if matches!(inner.slot, CacheSlot::Cached { .. }) {
            inner.slot = CacheSlot::Empty;
        }
        self.changed.notify_all();
    }
}

impl<T> TtlCache<T> {
    pub const fn new(ttl: Duration) -> Self {
        Self {
            origin: OnceLock::new(),
            core: TtlCacheCore::new(ttl),
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "macOS platform adapter caches OS snapshot reads against monotonic TTL"
    )]
    fn now(&self) -> Duration {
        let origin = *self.origin.get_or_init(Instant::now);
        Instant::now().saturating_duration_since(origin)
    }

    pub fn get_or_refresh(&self, f: impl FnOnce() -> T) -> Arc<T> {
        self.core.get_or_refresh_with_clock(|| self.now(), f)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn get_or_try_refresh<E>(&self, f: impl FnOnce() -> Result<T, E>) -> Result<Arc<T>, E> {
        self.core.try_get_or_refresh_with_clock(|| self.now(), f)
    }

    pub fn invalidate(&self) {
        self.core.invalidate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use tear_pbt::prelude::*;

    struct TestClock(AtomicU64);

    impl TestClock {
        const fn new(ms: u64) -> Self {
            Self(AtomicU64::new(ms))
        }

        fn now(&self) -> Duration {
            Duration::from_millis(self.0.load(Ordering::SeqCst))
        }

        fn advance_ms(&self, delta: u64) {
            self.0.fetch_add(delta, Ordering::SeqCst);
        }
    }

    struct Gate {
        open: Mutex<bool>,
        cv: Condvar,
    }

    impl Gate {
        const fn new() -> Self {
            Self {
                open: Mutex::new(false),
                cv: Condvar::new(),
            }
        }

        fn wait(&self) {
            let mut open = lock_unpoisoned(&self.open);
            while !*open {
                open = match self.cv.wait(open) {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
            }
        }

        fn open(&self) {
            let mut open = lock_unpoisoned(&self.open);
            *open = true;
            self.cv.notify_all();
        }
    }

    #[test]
    fn single_flight_coalesces_concurrent_misses_and_stamps_after_refresh() {
        let cache = Arc::new(TtlCacheCore::new(Duration::from_millis(20)));
        let clock = Arc::new(TestClock::new(0));
        let calls = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(Gate::new());
        let release = Arc::new(Gate::new());

        let leader = {
            let cache = Arc::clone(&cache);
            let clock = Arc::clone(&clock);
            let calls = Arc::clone(&calls);
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            std::thread::spawn(move || {
                *cache.get_or_refresh_with_clock(
                    || clock.now(),
                    || {
                        calls.fetch_add(1, Ordering::SeqCst);
                        entered.open();
                        release.wait();
                        clock.advance_ms(30);
                        7u32
                    },
                )
            })
        };

        entered.wait();
        assert!(cache.check_invariants().is_ok());

        let follower = {
            let cache = Arc::clone(&cache);
            let clock = Arc::clone(&clock);
            let calls = Arc::clone(&calls);
            std::thread::spawn(move || {
                *cache.get_or_refresh_with_clock(
                    || clock.now(),
                    || {
                        calls.fetch_add(1, Ordering::SeqCst);
                        99u32
                    },
                )
            })
        };

        cache.wait_for_waiters(1);
        release.open();
        assert_eq!(leader.join().expect("leader joins"), 7);
        assert_eq!(follower.join().expect("follower joins"), 7);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(cache.check_invariants().is_ok());

        clock.advance_ms(19);
        let cached = cache.get_or_refresh_with_clock(
            || clock.now(),
            || {
                calls.fetch_add(1, Ordering::SeqCst);
                9u32
            },
        );
        assert_eq!(*cached, 7);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        clock.advance_ms(1);
        let refreshed = cache.get_or_refresh_with_clock(
            || clock.now(),
            || {
                calls.fetch_add(1, Ordering::SeqCst);
                11u32
            },
        );
        assert_eq!(*refreshed, 11);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(cache.check_invariants().is_ok());
    }

    #[test]
    fn invalidate_forces_refresh() {
        let cache = TtlCacheCore::new(Duration::from_secs(60));
        let calls = AtomicUsize::new(0);
        let t0 = Duration::from_secs(10);
        assert_eq!(
            *cache.get_or_refresh_at(t0, || {
                calls.fetch_add(1, Ordering::SeqCst);
                1
            }),
            1
        );
        assert!(cache.check_invariants().is_ok());
        cache.invalidate();
        assert!(cache.check_invariants().is_ok());
        assert_eq!(
            *cache.get_or_refresh_at(t0, || {
                calls.fetch_add(1, Ordering::SeqCst);
                2
            }),
            2
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(cache.check_invariants().is_ok());
    }

    #[test]
    fn try_refresh_error_is_never_cached_and_unblocks_waiter() {
        let cache = Arc::new(TtlCacheCore::new(Duration::from_secs(60)));
        let entered = Arc::new(Gate::new());
        let release = Arc::new(Gate::new());
        let t0 = Duration::from_secs(5);

        let leader = {
            let cache = Arc::clone(&cache);
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            std::thread::spawn(move || {
                cache.try_get_or_refresh_at(t0, || {
                    entered.open();
                    release.wait();
                    Err::<u32, _>("transient failure")
                })
            })
        };

        entered.wait();
        let follower = {
            let cache = Arc::clone(&cache);
            std::thread::spawn(move || cache.try_get_or_refresh_at(t0, || Ok::<u32, &str>(42)))
        };

        cache.wait_for_waiters(1);
        release.open();
        assert_eq!(
            leader.join().expect("leader joins"),
            Err("transient failure")
        );
        assert_eq!(follower.join().expect("follower joins").map(|v| *v), Ok(42));
        assert!(cache.check_invariants().is_ok());

        let hit = cache.try_get_or_refresh_at(t0, || Err::<u32, _>("should not run"));
        assert_eq!(hit.map(|v| *v), Ok(42));
        assert!(cache.check_invariants().is_ok());
    }

    #[test]
    fn invalidation_during_refresh_prevents_stale_writeback_and_unblocks_waiter() {
        let cache = Arc::new(TtlCacheCore::new(Duration::from_secs(60)));
        let entered = Arc::new(Gate::new());
        let release = Arc::new(Gate::new());
        let t0 = Duration::from_secs(1);

        let leader = {
            let cache = Arc::clone(&cache);
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            std::thread::spawn(move || {
                cache.try_get_or_refresh_at(t0, || {
                    entered.open();
                    release.wait();
                    Ok::<u32, ()>(1)
                })
            })
        };

        entered.wait();
        let follower = {
            let cache = Arc::clone(&cache);
            std::thread::spawn(move || cache.try_get_or_refresh_at(t0, || Ok::<u32, ()>(2)))
        };

        cache.wait_for_waiters(1);
        cache.invalidate();
        assert!(cache.check_invariants().is_ok());
        release.open();

        assert_eq!(leader.join().expect("leader joins").map(|v| *v), Ok(1));
        assert_eq!(follower.join().expect("follower joins").map(|v| *v), Ok(2));
        assert!(cache.check_invariants().is_ok());

        let cached = cache.get_or_refresh_at(t0, || 999);
        assert_eq!(*cached, 2);
        assert!(cache.check_invariants().is_ok());
    }

    #[test]
    fn panic_during_refresh_releases_slot_and_unblocks_waiter() {
        let cache = Arc::new(TtlCacheCore::new(Duration::from_secs(60)));
        let entered = Arc::new(Gate::new());
        let release = Arc::new(Gate::new());
        let t0 = Duration::from_secs(2);

        let leader = {
            let cache = Arc::clone(&cache);
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            std::thread::spawn(move || {
                cache.get_or_refresh_at(t0, || {
                    entered.open();
                    release.wait();
                    panic!("simulated refresh panic");
                })
            })
        };

        entered.wait();
        let follower = {
            let cache = Arc::clone(&cache);
            std::thread::spawn(move || *cache.get_or_refresh_at(t0, || 77u32))
        };

        cache.wait_for_waiters(1);
        release.open();
        assert!(leader.join().is_err());
        assert_eq!(follower.join().expect("follower joins"), 77);
        assert!(cache.check_invariants().is_ok());
    }

    #[test]
    fn ttl_cache_wrapper_get_or_try_refresh_never_caches_err() {
        let cache = TtlCache::new(Duration::from_secs(60));
        let err = cache.get_or_try_refresh(|| Err::<u32, _>("boom"));
        assert_eq!(err, Err("boom"));

        let ok = cache.get_or_try_refresh(|| Ok::<u32, &str>(5));
        assert_eq!(ok.map(|v| *v), Ok(5));

        let hit = cache.get_or_try_refresh(|| Err::<u32, _>("must not run"));
        assert_eq!(hit.map(|v| *v), Ok(5));

        cache.invalidate();
        let after = cache.get_or_refresh(|| 9);
        assert_eq!(*after, 9);
    }

    #[derive(Clone, Debug)]
    enum CacheOp {
        GetOk {
            delta_ms: u64,
            stamp_delta_ms: u64,
            val: u32,
        },
        GetInfallible {
            delta_ms: u64,
            stamp_delta_ms: u64,
            val: u32,
        },
        GetErr {
            delta_ms: u64,
            stamp_delta_ms: u64,
        },
        GetMidInvalidate {
            delta_ms: u64,
            stamp_delta_ms: u64,
            val: u32,
        },
        Invalidate {
            delta_ms: u64,
        },
        NonMonotonicGet {
            back_ms: u64,
            val: u32,
        },
    }

    fn cache_op_gen() -> Gen<CacheOp> {
        gens::tuple((
            gens::u8_range(0..=5),
            gens::constant_from([0u64, 1, 2, 5, 10, 25]),
            gens::constant_from([0u64, 1, 3, 10]),
            gens::u32_range(0..=100),
        ))
        .map(|(tag, delta_ms, stamp_delta_ms, val)| match tag {
            0 => CacheOp::GetOk {
                delta_ms,
                stamp_delta_ms,
                val,
            },
            1 => CacheOp::GetInfallible {
                delta_ms,
                stamp_delta_ms,
                val,
            },
            2 => CacheOp::GetErr {
                delta_ms,
                stamp_delta_ms,
            },
            3 => CacheOp::GetMidInvalidate {
                delta_ms,
                stamp_delta_ms,
                val,
            },
            4 => CacheOp::Invalidate { delta_ms },
            _ => CacheOp::NonMonotonicGet {
                back_ms: delta_ms.max(1),
                val,
            },
        })
    }

    #[tear_pbt::test]
    fn ttl_cache_core_ttl_boundary_is_strictly_less_than() {
        let g = gens::tuple((
            gens::u64_range(1..=500),
            gens::u64_range(0..=10_000),
            gens::u32_range(0..=1_000),
            gens::u32_range(0..=1_000),
        ));
        property(g, |_cx, (ttl_ms, t0_ms, v1, v2)| {
            let ttl = Duration::from_millis(ttl_ms);
            let t0 = Duration::from_millis(t0_ms);
            let cache = TtlCacheCore::new(ttl);
            let calls = AtomicUsize::new(0);

            let first = cache.get_or_refresh_at(t0, || {
                calls.fetch_add(1, Ordering::SeqCst);
                v1
            });
            prop_assert_eq!(*first, v1);
            prop_assert_eq!(calls.load(Ordering::SeqCst), 1);
            prop_assert!(cache.check_invariants().is_ok());

            let just_before = t0 + Duration::from_millis(ttl_ms - 1);
            let hit = cache.get_or_refresh_at(just_before, || {
                calls.fetch_add(1, Ordering::SeqCst);
                v2
            });
            prop_assert_eq!(*hit, v1);
            prop_assert_eq!(calls.load(Ordering::SeqCst), 1);
            prop_assert!(cache.check_invariants().is_ok());

            let at_boundary = t0 + ttl;
            let miss = cache.get_or_refresh_at(at_boundary, || {
                calls.fetch_add(1, Ordering::SeqCst);
                v2
            });
            prop_assert_eq!(*miss, v2);
            prop_assert_eq!(calls.load(Ordering::SeqCst), 2);
            prop_assert!(cache.check_invariants().is_ok());
        })
        .check();
    }

    #[tear_pbt::test]
    fn ttl_cache_core_matches_reference_model_and_holds_invariants() {
        let g = gens::tuple((
            gens::constant_from([0u64, 1, 2, 5, 10, 50]),
            gens::vec(cache_op_gen(), 0..=40),
        ));
        property(g, |_cx, (ttl_ms, ops)| {
            let ttl = Duration::from_millis(ttl_ms);
            let cache = TtlCacheCore::new(ttl);
            let clock = TestClock::new(100);
            let mut model: Option<(Duration, u32)> = None;
            prop_assert!(cache.check_invariants().is_ok());

            for op in ops {
                match op {
                    CacheOp::GetOk {
                        delta_ms,
                        stamp_delta_ms,
                        val,
                    } => {
                        clock.advance_ms(delta_ms);
                        let check_now = clock.now();
                        let expected_hit = model.and_then(|(at, v)| {
                            check_now
                                .checked_sub(at)
                                .is_some_and(|age| age < ttl)
                                .then_some(v)
                        });
                        let mut ran = false;
                        let got = cache.try_get_or_refresh_with_clock(
                            || clock.now(),
                            || {
                                ran = true;
                                clock.advance_ms(stamp_delta_ms);
                                Ok::<u32, ()>(val)
                            },
                        );
                        match expected_hit {
                            Some(v) => {
                                prop_assert!(!ran);
                                prop_assert_eq!(got.map(|x| *x), Ok(v));
                            }
                            None => {
                                prop_assert!(ran);
                                prop_assert_eq!(got.map(|x| *x), Ok(val));
                                model = (!ttl.is_zero()).then_some((clock.now(), val));
                            }
                        }
                    }
                    CacheOp::GetInfallible {
                        delta_ms,
                        stamp_delta_ms,
                        val,
                    } => {
                        clock.advance_ms(delta_ms);
                        let check_now = clock.now();
                        let expected_hit = model.and_then(|(at, v)| {
                            check_now
                                .checked_sub(at)
                                .is_some_and(|age| age < ttl)
                                .then_some(v)
                        });
                        let mut ran = false;
                        let got = cache.get_or_refresh_with_clock(
                            || clock.now(),
                            || {
                                ran = true;
                                clock.advance_ms(stamp_delta_ms);
                                val
                            },
                        );
                        match expected_hit {
                            Some(v) => {
                                prop_assert!(!ran);
                                prop_assert_eq!(*got, v);
                            }
                            None => {
                                prop_assert!(ran);
                                prop_assert_eq!(*got, val);
                                model = (!ttl.is_zero()).then_some((clock.now(), val));
                            }
                        }
                    }
                    CacheOp::GetErr {
                        delta_ms,
                        stamp_delta_ms,
                    } => {
                        clock.advance_ms(delta_ms);
                        let check_now = clock.now();
                        let expected_hit = model.and_then(|(at, v)| {
                            check_now
                                .checked_sub(at)
                                .is_some_and(|age| age < ttl)
                                .then_some(v)
                        });
                        let mut ran = false;
                        let got = cache.try_get_or_refresh_with_clock(
                            || clock.now(),
                            || {
                                ran = true;
                                clock.advance_ms(stamp_delta_ms);
                                Err::<u32, _>("fail")
                            },
                        );
                        match expected_hit {
                            Some(v) => {
                                prop_assert!(!ran);
                                prop_assert_eq!(got.map(|x| *x), Ok(v));
                            }
                            None => {
                                prop_assert!(ran);
                                prop_assert_eq!(got, Err("fail"));
                                model = None;
                            }
                        }
                    }
                    CacheOp::GetMidInvalidate {
                        delta_ms,
                        stamp_delta_ms,
                        val,
                    } => {
                        clock.advance_ms(delta_ms);
                        let check_now = clock.now();
                        let expected_hit = model.and_then(|(at, v)| {
                            check_now
                                .checked_sub(at)
                                .is_some_and(|age| age < ttl)
                                .then_some(v)
                        });
                        let mut ran = false;
                        let got = cache.try_get_or_refresh_with_clock(
                            || clock.now(),
                            || {
                                ran = true;
                                clock.advance_ms(stamp_delta_ms);
                                cache.invalidate();
                                Ok::<u32, ()>(val)
                            },
                        );
                        match expected_hit {
                            Some(v) => {
                                prop_assert!(!ran);
                                prop_assert_eq!(got.map(|x| *x), Ok(v));
                            }
                            None => {
                                prop_assert!(ran);
                                prop_assert_eq!(got.map(|x| *x), Ok(val));
                                model = None;
                            }
                        }
                    }
                    CacheOp::Invalidate { delta_ms } => {
                        clock.advance_ms(delta_ms);
                        cache.invalidate();
                        model = None;
                    }
                    CacheOp::NonMonotonicGet { back_ms, val } => {
                        let probe_now = clock.now().saturating_sub(Duration::from_millis(back_ms));
                        let expected_hit = model.and_then(|(at, v)| {
                            probe_now
                                .checked_sub(at)
                                .is_some_and(|age| age < ttl)
                                .then_some(v)
                        });
                        let mut ran = false;
                        let got = cache.try_get_or_refresh_at(probe_now, || {
                            ran = true;
                            Ok::<u32, ()>(val)
                        });
                        match expected_hit {
                            Some(v) => {
                                prop_assert!(!ran);
                                prop_assert_eq!(got.map(|x| *x), Ok(v));
                            }
                            None => {
                                prop_assert!(ran);
                                prop_assert_eq!(got.map(|x| *x), Ok(val));
                                model = (!ttl.is_zero()).then_some((probe_now, val));
                            }
                        }
                    }
                }
                prop_assert!(cache.check_invariants().is_ok());
            }
        })
        .check();
    }
}
