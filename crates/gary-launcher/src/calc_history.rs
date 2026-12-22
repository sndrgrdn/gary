//! Persistent 90-day calculator history store for Launcher.

use std::fs;
use std::path::Path;

use gary_types::{InvariantViolation, ensure};
use serde::{Deserialize, Serialize};

/// Maximum entries retained in [`CalcHistoryStore`].
pub const MAX_CALC_HISTORY: usize = 100;

/// Retention window (90 days) for calculator history entries.
pub const CALC_HISTORY_RETENTION_SECS: u64 = 90 * 86_400;

/// One saved calculator or conversion result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalcHistoryEntry {
    pub query: String,
    pub display: String,
    pub copy_value: String,
    pub timestamp_unix: u64,
}

/// Bounded 90-day calculator history persisted atomically as JSON.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CalcHistoryStore {
    entries: Vec<CalcHistoryEntry>,
}

impl CalcHistoryStore {
    /// Creates an empty calculator history store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns all entries ordered newest first.
    #[must_use]
    pub fn entries(&self) -> &[CalcHistoryEntry] {
        &self.entries
    }

    /// Filters entries matching `query` (case-insensitive substring on query or result).
    #[must_use]
    pub fn filter(&self, query: &str) -> Vec<&CalcHistoryEntry> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return self.entries.iter().collect();
        }
        self.entries
            .iter()
            .filter(|e| {
                e.query.to_lowercase().contains(&q) || e.display.to_lowercase().contains(&q)
            })
            .collect()
    }

    /// Records a new calculation at `now_unix`, deduplicating identical consecutive queries.
    pub fn record(&mut self, query: &str, display: &str, copy_value: &str, now_unix: u64) {
        let q = query.trim();
        if q.is_empty() || display.is_empty() {
            return;
        }
        self.entries.retain(|e| e.query != q);
        self.entries.insert(
            0,
            CalcHistoryEntry {
                query: q.to_owned(),
                display: display.to_owned(),
                copy_value: copy_value.to_owned(),
                timestamp_unix: now_unix,
            },
        );
        self.prune(now_unix);
    }

    /// Removes the entry matching `query`.
    pub fn remove_by_query(&mut self, query: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.query != query);
        self.entries.len() < before
    }

    /// Prunes entries older than [`CALC_HISTORY_RETENTION_SECS`] and caps length.
    pub fn prune(&mut self, now_unix: u64) {
        let cutoff = now_unix.saturating_sub(CALC_HISTORY_RETENTION_SECS);
        self.entries
            .retain(|e| !e.query.is_empty() && e.timestamp_unix >= cutoff);
        if self.entries.len() > MAX_CALC_HISTORY {
            self.entries.truncate(MAX_CALC_HISTORY);
        }
    }

    /// Loads calculator history from `path`, returning an empty store on error.
    #[must_use]
    pub fn load(path: &Path, now_unix: u64) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return Self::new();
        };
        let Ok(mut store) = serde_json::from_slice::<Self>(&bytes) else {
            return Self::new();
        };
        store.prune(now_unix);
        store
    }

    /// Atomically saves calculator history to `path`.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        gary_config::atomic::write_json_atomic(path, self).map_err(|e| e.to_string())
    }

    /// Checks store bounds invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.entries.len() <= MAX_CALC_HISTORY,
            "CalcHistoryStore",
            || {
                format!(
                    "entries length {} exceeds {MAX_CALC_HISTORY}",
                    self.entries.len()
                )
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::{CALC_HISTORY_RETENTION_SECS, CalcHistoryStore, MAX_CALC_HISTORY};

    #[tear_pbt::test]
    fn calc_history_dedups_prunes_and_round_trips() {
        property(gens::constant(()), |_cx, ()| {
            let mut store = CalcHistoryStore::new();
            let now = 20_000_000u64;
            store.record("old", "1", "1", now - CALC_HISTORY_RETENTION_SECS - 10);
            for i in 0..(MAX_CALC_HISTORY + 5) {
                store.record(
                    &format!("{i}+1"),
                    &format!("{}", i + 1),
                    &format!("{}", i + 1),
                    now + i as u64,
                );
            }
            prop_assert_eq!(store.entries().len(), MAX_CALC_HISTORY);
            prop_assert!(store.filter("old").is_empty());
            prop_assert_eq!(
                store.entries().first().map(|e| e.query.as_str()),
                Some("104+1")
            );
            prop_assert!(store.remove_by_query("104+1"));
            prop_assert!(store.check_invariants().is_ok());
        })
        .check();
    }
}
