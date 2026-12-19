//! Pure subsequence fuzzy scorer and exponential-decay frecency store.

use std::collections::BTreeMap;

use gary_types::{InvariantViolation, ensure};

use crate::catalog::AppEntry;

/// Default exponential half-life for frecency decay (7 days in seconds).
pub const DEFAULT_HALF_LIFE_SECS: u64 = 7 * 24 * 60 * 60;

const SCORE_BASE_MATCH: i64 = 10;
const SCORE_PREFIX_BONUS: i64 = 40;
const SCORE_EXACT_MATCH_BONUS: i64 = 100;
const SCORE_WORD_BOUNDARY: i64 = 24;
const SCORE_CAMEL_BOUNDARY: i64 = 20;
const SCORE_CONSECUTIVE: i64 = 16;
const SCORE_EXACT_CASE: i64 = 2;
const SCORE_GAP_PENALTY: i64 = 1;
const SCORE_KEYWORD_DISCOUNT: i64 = 20;

/// Per-item launch statistics tracked by [`FrecencyStore`].
#[derive(Debug, Clone, PartialEq)]
pub struct FrecencyRecord {
    /// Total recorded launches for this item.
    pub launches: u32,
    /// Timestamp (seconds) of the most recent launch.
    pub last_used_secs: u64,
    /// Decayed launch weight accumulated at `last_used_secs`.
    pub weight: f64,
}

/// Deterministic frecency store using exponential half-life decay with explicit timestamps.
#[derive(Debug, Clone, PartialEq)]
pub struct FrecencyStore {
    half_life_secs: f64,
    records: BTreeMap<String, FrecencyRecord>,
}

impl Default for FrecencyStore {
    fn default() -> Self {
        Self::new(DEFAULT_HALF_LIFE_SECS)
    }
}

impl FrecencyStore {
    /// Creates an empty store with the given half-life in seconds (clamped to at least 1 second).
    #[must_use]
    pub fn new(half_life_secs: u64) -> Self {
        Self {
            half_life_secs: half_life_secs.max(1) as f64,
            records: BTreeMap::new(),
        }
    }

    /// Records a launch of `id` at `now_secs`, decaying any prior weight before adding `1.0`.
    pub fn record_launch(&mut self, id: &str, now_secs: u64) {
        let half_life = self.half_life_secs;
        match self.records.get_mut(id) {
            Some(rec) => {
                let decayed = decay_weight(rec.weight, rec.last_used_secs, now_secs, half_life);
                rec.weight = decayed + 1.0;
                rec.launches = rec.launches.saturating_add(1);
                rec.last_used_secs = rec.last_used_secs.max(now_secs);
            }
            None => {
                self.records.insert(
                    id.to_owned(),
                    FrecencyRecord {
                        launches: 1,
                        last_used_secs: now_secs,
                        weight: 1.0,
                    },
                );
            }
        }
    }

    /// Computes the current decayed frecency score for `id` at `now_secs`.
    #[must_use]
    pub fn score(&self, id: &str, now_secs: u64) -> f64 {
        self.records.get(id).map_or(0.0, |rec| {
            decay_weight(
                rec.weight,
                rec.last_used_secs,
                now_secs,
                self.half_life_secs,
            )
        })
    }

    /// Returns the stored record for `id`, if any.
    #[must_use]
    pub fn record(&self, id: &str) -> Option<&FrecencyRecord> {
        self.records.get(id)
    }

    /// Verifies that all stored weights and configuration values are finite and non-negative.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.half_life_secs.is_finite() && self.half_life_secs >= 1.0,
            "FrecencyStore",
            || {
                format!(
                    "half_life_secs must be finite and >= 1.0, got {}",
                    self.half_life_secs
                )
            },
        )?;
        for (id, rec) in &self.records {
            ensure(
                rec.weight.is_finite() && rec.weight >= 0.0,
                "FrecencyStore",
                || format!("record {id} has invalid weight {}", rec.weight),
            )?;
            ensure(rec.launches > 0, "FrecencyStore", || {
                format!("record {id} has zero launches")
            })?;
        }
        Ok(())
    }
}

fn decay_weight(weight: f64, last_used_secs: u64, now_secs: u64, half_life_secs: f64) -> f64 {
    let elapsed = now_secs.saturating_sub(last_used_secs) as f64;
    if elapsed == 0.0 {
        return weight;
    }
    let factor = 0.5_f64.powf(elapsed / half_life_secs);
    let result = weight * factor;
    if result.is_finite() && result >= 0.0 {
        result
    } else {
        0.0
    }
}

/// One ranked application result with its fuzzy and frecency scores.
#[derive(Debug, Clone, PartialEq)]
pub struct RankedApp {
    /// Matched application entry.
    pub entry: AppEntry,
    /// Subsequence fuzzy score (`0` when query is empty).
    pub fuzzy_score: i64,
    /// Decayed frecency score at the query timestamp.
    pub frecency: f64,
}

/// Scores `query` against `candidate` as a case-insensitive subsequence.
///
/// Rewards prefix matches, exact matches, word boundaries, camelCase boundaries,
/// consecutive runs, and exact-case matches. Returns `Some(0)` for an empty query
/// and `None` when `query` is not a subsequence of `candidate`.
#[must_use]
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i64> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Some(0);
    }

    let q_orig: Vec<char> = trimmed.chars().collect();
    let q_lower: Vec<char> = q_orig
        .iter()
        .map(|&ch| ch.to_lowercase().next().unwrap_or(ch))
        .collect();
    let c_orig: Vec<char> = candidate.chars().collect();
    let c_lower: Vec<char> = c_orig
        .iter()
        .map(|&ch| ch.to_lowercase().next().unwrap_or(ch))
        .collect();

    if q_lower.len() > c_lower.len() || !is_subsequence(&q_lower, &c_lower) {
        return None;
    }

    let bonuses = compute_boundary_bonuses(&c_orig);
    let c_len = c_orig.len();
    let mut prev_row: Vec<Option<i64>> = vec![None; c_len];
    let mut curr_row: Vec<Option<i64>> = vec![None; c_len];

    for (qi, (&ql, &qo)) in q_lower.iter().zip(q_orig.iter()).enumerate() {
        curr_row.fill(None);
        let mut best_gap: Option<i64> = None;

        for (ci, ((&cl, &co), &boundary)) in c_lower
            .iter()
            .zip(c_orig.iter())
            .zip(bonuses.iter())
            .enumerate()
        {
            if cl == ql {
                let case_bonus = if co == qo { SCORE_EXACT_CASE } else { 0 };
                let score = if qi == 0 {
                    let prefix_bonus = if ci == 0 { SCORE_PREFIX_BONUS } else { 0 };
                    Some(
                        SCORE_BASE_MATCH + prefix_bonus + boundary + case_bonus
                            - (ci as i64) * SCORE_GAP_PENALTY,
                    )
                } else {
                    let consec = ci
                        .checked_sub(1)
                        .and_then(|prev_ci| prev_row.get(prev_ci).copied().flatten())
                        .map(|s| s + SCORE_BASE_MATCH + SCORE_CONSECUTIVE + boundary + case_bonus);
                    let gapped = best_gap.map(|s| s + SCORE_BASE_MATCH + boundary + case_bonus);
                    max_opt(consec, gapped)
                };
                if let Some(slot) = curr_row.get_mut(ci) {
                    *slot = score;
                }
            }

            if qi > 0 {
                let decayed = best_gap.map(|s| s - SCORE_GAP_PENALTY);
                let from_prev = prev_row.get(ci).copied().flatten();
                best_gap = max_opt(decayed, from_prev);
            }
        }

        std::mem::swap(&mut prev_row, &mut curr_row);
    }

    let best = prev_row.into_iter().flatten().max()?;
    let exact_bonus = if q_lower.len() == c_lower.len() {
        SCORE_EXACT_MATCH_BONUS
    } else {
        0
    };
    Some(best + exact_bonus - (c_len as i64))
}

/// Ranks `apps` against `query` using [`fuzzy_score`] and `frecency` at `now_secs`,
/// breaking ties deterministically by frecency descending then lexicographical name ascending.
#[must_use]
pub fn rank_apps(
    query: &str,
    apps: &[AppEntry],
    frecency: &FrecencyStore,
    now_secs: u64,
) -> Vec<RankedApp> {
    let mut ranked: Vec<RankedApp> = apps
        .iter()
        .filter_map(|app| {
            let name_score = fuzzy_score(query, &app.name);
            let keyword_score = app
                .keywords
                .iter()
                .filter_map(|kw| fuzzy_score(query, kw))
                .max()
                .map(|s| s - SCORE_KEYWORD_DISCOUNT);
            let best_score = max_opt(name_score, keyword_score)?;
            Some(RankedApp {
                entry: app.clone(),
                fuzzy_score: best_score,
                frecency: frecency.score(&app.id, now_secs),
            })
        })
        .collect();

    ranked.sort_by(|a, b| {
        b.fuzzy_score
            .cmp(&a.fuzzy_score)
            .then_with(|| b.frecency.total_cmp(&a.frecency))
            .then_with(|| {
                a.entry
                    .name
                    .to_ascii_lowercase()
                    .cmp(&b.entry.name.to_ascii_lowercase())
            })
            .then_with(|| a.entry.name.cmp(&b.entry.name))
            .then_with(|| a.entry.id.cmp(&b.entry.id))
    });

    ranked
}

fn is_subsequence(needle: &[char], haystack: &[char]) -> bool {
    let mut needle_iter = needle.iter();
    let Some(mut target) = needle_iter.next() else {
        return true;
    };
    for ch in haystack {
        if ch == target {
            match needle_iter.next() {
                Some(next) => target = next,
                None => return true,
            }
        }
    }
    false
}

fn compute_boundary_bonuses(chars: &[char]) -> Vec<i64> {
    let mut bonuses = Vec::with_capacity(chars.len());
    let mut prev: Option<char> = None;
    for &ch in chars {
        let bonus = match prev {
            None => SCORE_WORD_BOUNDARY,
            Some(p) if is_word_separator(p) => SCORE_WORD_BOUNDARY,
            Some(p) if p.is_lowercase() && ch.is_uppercase() => SCORE_CAMEL_BOUNDARY,
            Some(_) => 0,
        };
        bonuses.push(bonus);
        prev = Some(ch);
    }
    bonuses
}

fn max_opt(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (x, y) => x.or(y),
    }
}

fn is_word_separator(ch: char) -> bool {
    matches!(ch, ' ' | '-' | '_' | '.' | '/')
}
