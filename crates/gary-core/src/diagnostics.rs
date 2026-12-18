//! M10 `Diagnostics`: bounded frame timing profiler and deterministic event trace ring.

use std::collections::VecDeque;

use gary_types::{Instant, InvariantViolation, ensure};

const MAX_FRAMES: usize = 600;
const MAX_TRACE: usize = 256;

/// One recorded frame measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSample {
    pub at: Instant,
    pub duration_ns: u64,
    pub interval_ns: u64,
}

/// Summary percentiles computed over the frame ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameStats {
    pub count: usize,
    pub p50_ns: u64,
    pub p95_ns: u64,
    pub p99_ns: u64,
    pub max_ns: u64,
}

/// One trace entry with a monotonic cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceEntry {
    pub seq: u64,
    pub at: Instant,
    pub summary: String,
}

/// M10: Bounded diagnostic telemetry rings.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Diagnostics {
    frames: VecDeque<FrameSample>,
    trace: VecDeque<TraceEntry>,
    next_seq: u64,
}

impl Diagnostics {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_frame(&mut self, at: Instant, duration_ns: u64, interval_ns: u64) {
        if self.frames.len() == MAX_FRAMES {
            self.frames.pop_front();
        }
        self.frames.push_back(FrameSample {
            at,
            duration_ns,
            interval_ns,
        });
    }

    pub fn record_trace(&mut self, at: Instant, summary: impl Into<String>) {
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

    #[must_use]
    pub fn frame_stats(&self) -> FrameStats {
        if self.frames.is_empty() {
            return FrameStats::default();
        }
        let mut durations: Vec<u64> = self.frames.iter().map(|f| f.duration_ns).collect();
        durations.sort_unstable();
        let len = durations.len();
        let idx = |pct: usize| -> usize { ((len.saturating_sub(1)) * pct) / 100 };
        FrameStats {
            count: len,
            p50_ns: durations[idx(50)],
            p95_ns: durations[idx(95)],
            p99_ns: durations[idx(99)],
            max_ns: durations[len - 1],
        }
    }

    /// Returns trace entries with `seq >= cursor`.
    #[must_use]
    pub fn trace_since(&self, cursor: u64) -> Vec<&TraceEntry> {
        self.trace.iter().filter(|e| e.seq >= cursor).collect()
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(self.frames.len() <= MAX_FRAMES, "Diagnostics", || {
            format!("frames {} > {MAX_FRAMES}", self.frames.len())
        })?;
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
        Ok(())
    }
}
