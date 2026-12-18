//! Sliding-window restart budget used by plugin slots and the process supervisor.

use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::time::Duration;

use crate::invariant::{InvariantViolation, ensure};
use crate::time::Instant;

/// Result of recording a failure against a [`RestartBudget`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartOutcome {
    /// Failure count is still within budget; caller may restart.
    Allow { failures_in_window: usize },
    /// Failure limit reached within the window; caller must stop restarting.
    Exhausted { failures_in_window: usize },
}

/// Deterministic sliding-window failure tracker (for example 5 failures in 60 seconds).
///
/// Timestamps are clamped monotonically to the latest recorded instant so a backwards clock input
/// never breaks ordering, and the queue retains at most `limit` timestamps within `window`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestartBudget {
    limit: NonZeroUsize,
    window: Duration,
    failures: VecDeque<Instant>,
}

impl RestartBudget {
    /// Default Gary restart budget: 5 failures within 60 seconds.
    #[must_use]
    pub fn default_budget() -> Self {
        Self {
            limit: NonZeroUsize::MIN.saturating_add(4),
            window: Duration::from_secs(60),
            failures: VecDeque::new(),
        }
    }

    /// Creates a budget allowing up to `limit - 1` restarts within `window`; the `limit`-th
    /// failure inside `window` exhausts the budget.
    #[must_use]
    pub fn new(limit: NonZeroUsize, window: Duration) -> Self {
        Self {
            limit,
            window,
            failures: VecDeque::new(),
        }
    }

    #[must_use]
    pub const fn limit(&self) -> usize {
        self.limit.get()
    }

    #[must_use]
    pub const fn window(&self) -> Duration {
        self.window
    }

    /// Records a failure at `now`, clamping `now` to be non-decreasing relative to prior failures,
    /// pruning entries older than `window`, and keeping at most `limit` entries.
    #[must_use]
    pub fn record(&mut self, now: Instant) -> RestartOutcome {
        let effective = self
            .failures
            .back()
            .copied()
            .map_or(now, |last| now.max(last));
        self.prune(effective);
        if self.failures.len() == self.limit.get() {
            self.failures.pop_front();
        }
        self.failures.push_back(effective);
        let count = self.failures.len();
        if count >= self.limit.get() {
            RestartOutcome::Exhausted {
                failures_in_window: count,
            }
        } else {
            RestartOutcome::Allow {
                failures_in_window: count,
            }
        }
    }

    /// Clears recorded failures.
    pub fn reset(&mut self) {
        self.failures.clear();
    }

    /// Number of recorded failures at or before `now` whose age is `<= window`.
    #[must_use]
    pub fn count_at(&self, now: Instant) -> usize {
        self.failures
            .iter()
            .filter(|&&t| now.checked_since(t).is_some_and(|age| age <= self.window))
            .count()
    }

    fn prune(&mut self, now: Instant) {
        while let Some(&front) = self.failures.front() {
            if now.saturating_since(front) > self.window {
                self.failures.pop_front();
            } else {
                break;
            }
        }
    }

    /// Verifies non-decreasing order, bounded length (`<= limit`), and span (`back - front <= window`).
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.failures.len() <= self.limit.get(),
            "RestartBudget",
            || {
                format!(
                    "stored {} failures > limit {}",
                    self.failures.len(),
                    self.limit
                )
            },
        )?;
        let items: Vec<Instant> = self.failures.iter().copied().collect();
        for pair in items.windows(2) {
            if let [a, b] = pair {
                ensure(a <= b, "RestartBudget", || {
                    format!("timestamps out of order: {a} > {b}")
                })?;
            }
        }
        if let (Some(&first), Some(&last)) = (self.failures.front(), self.failures.back()) {
            ensure(
                last.saturating_since(first) <= self.window,
                "RestartBudget",
                || format!("window span exceeded: {first}..{last} > {:?}", self.window),
            )?;
        }
        Ok(())
    }
}
