//! M10 `Diagnostics`: deterministic bounded event trace ring.

use std::borrow::Cow;
use std::collections::VecDeque;

use gary_types::{Instant, InvariantViolation, ensure};

const MAX_TRACE: usize = 256;

/// One trace entry with a monotonic cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceEntry {
    pub seq: u64,
    pub at: Instant,
    pub summary: Cow<'static, str>,
}

/// M10: Bounded diagnostic trace ring.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Diagnostics {
    trace: VecDeque<TraceEntry>,
    next_seq: u64,
}

impl Diagnostics {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_trace(&mut self, at: Instant, summary: impl Into<Cow<'static, str>>) {
        if self.trace.len() == MAX_TRACE {
            self.trace.pop_front();
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        self.trace.push_back(TraceEntry {
            seq,
            at,
            summary: summary.into(),
        });
    }

    /// Returns trace entries with `seq >= cursor`.
    #[must_use]
    pub fn trace_since(&self, cursor: u64) -> Vec<&TraceEntry> {
        self.trace.iter().filter(|e| e.seq >= cursor).collect()
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(self.trace.len() <= MAX_TRACE, "Diagnostics", || {
            format!("trace {} > {MAX_TRACE}", self.trace.len())
        })?;
        let seqs: Vec<u64> = self.trace.iter().map(|t| t.seq).collect();
        for pair in seqs.windows(2) {
            if let [a, b] = pair {
                ensure(a < b, "Diagnostics", || {
                    format!("trace seq out of order: {a} >= {b}")
                })?;
            }
        }
        if let Some(last) = self.trace.back() {
            ensure(last.seq < self.next_seq, "Diagnostics", || {
                format!("last trace seq {} >= next_seq {}", last.seq, self.next_seq)
            })?;
        }
        Ok(())
    }
}
