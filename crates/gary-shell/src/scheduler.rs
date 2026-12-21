//! Zero-idle-wake `Condvar` deadline signal, config-directory fingerprint watcher, and Rune
//! `Shortcut` translation helpers for [`crate::live`].

use std::fs;
use std::path::Path;
use std::sync::{Condvar, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use gary_types::{Instant, WallTime};

/// Explicit scheduler phase; once `Shutdown`, deadlines are never mutated again.
pub(crate) enum SchedulerState {
    Running { next_wake: Option<Instant> },
    Shutdown,
}

pub(crate) struct SchedulerSignal {
    pub state: Mutex<SchedulerState>,
    pub cvar: Condvar,
}

impl SchedulerSignal {
    pub fn new(initial_wake: Option<Instant>) -> Self {
        Self {
            state: Mutex::new(SchedulerState::Running {
                next_wake: initial_wake,
            }),
            cvar: Condvar::new(),
        }
    }

    pub fn set_deadline(&self, deadline: Option<Instant>) {
        let notify = {
            let guard = self.state.lock();
            if let Ok(mut st) = guard
                && let SchedulerState::Running { next_wake } = &mut *st
                && *next_wake != deadline
            {
                *next_wake = deadline;
                true
            } else {
                false
            }
        };
        if notify {
            self.cvar.notify_one();
        }
    }

    pub fn shutdown(&self) {
        let notify = {
            let guard = self.state.lock();
            if let Ok(mut st) = guard
                && !matches!(*st, SchedulerState::Shutdown)
            {
                *st = SchedulerState::Shutdown;
                true
            } else {
                false
            }
        };
        if notify {
            self.cvar.notify_all();
        }
    }
}

/// Samples current wall-clock time at the OS event-loop boundary.
#[must_use]
pub fn now_wall() -> WallTime {
    #[expect(
        clippy::disallowed_methods,
        reason = "live runtime samples wall clock at the OS event-loop boundary"
    )]
    let micros = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros().min(i64::MAX as u128) as i64)
        .unwrap_or(0);
    WallTime::from_micros(micros)
}

/// Computes deterministic monotonic [`Instant`] relative to `origin`.
#[must_use]
pub fn monotonic_since(origin: std::time::Instant) -> Instant {
    let ns = origin.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
    Instant::from_nanos(ns)
}

pub(crate) fn config_dir_fingerprint(dir: &Path) -> u64 {
    let mut hash: u64 = 14_695_981_039_346_656_037;
    let watch_files = [
        dir.join("shell.json"),
        dir.join("theme.json"),
        dir.join("palette.toml"),
        dir.join("plugins"),
    ];
    for path in watch_files {
        if let Ok(meta) = fs::metadata(&path)
            && let Ok(mtime) = meta.modified()
            && let Ok(dur) = mtime.duration_since(UNIX_EPOCH)
        {
            hash ^= dur.as_nanos() as u64;
            hash = hash.wrapping_mul(1_099_511_628_211);
        }
    }
    hash
}
