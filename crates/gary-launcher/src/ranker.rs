//! Pure subsequence fuzzy scorer and persistent exponential-decay frecency store.

use std::collections::BTreeMap;
use std::path::Path;

use gary_types::{InvariantViolation, ensure};

use crate::catalog::AppEntry;
use crate::frecency_io;

pub use crate::frecency_io::FrecencyIoError;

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

const STACK_DP_CAP: usize = 128;
const NEG_INF: i64 = i64::MIN / 4;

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
    half_life_secs: u64,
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
            half_life_secs: half_life_secs.max(1),
            records: BTreeMap::new(),
        }
    }

    /// Returns the configured exponential half-life in seconds.
    #[must_use]
    pub const fn half_life_secs(&self) -> u64 {
        self.half_life_secs
    }

    /// Returns all stored frecency records in deterministic key order.
    #[must_use]
    pub const fn records(&self) -> &BTreeMap<String, FrecencyRecord> {
        &self.records
    }

    /// Records a launch of `id` at `now_secs`, decaying any prior weight before adding `1.0`.
    pub fn record_launch(&mut self, id: &str, now_secs: u64) {
        let half_life = self.half_life_secs as f64;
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
                self.half_life_secs as f64,
            )
        })
    }

    /// Returns the stored record for `id`, if any.
    #[must_use]
    pub fn record(&self, id: &str) -> Option<&FrecencyRecord> {
        self.records.get(id)
    }

    /// Serializes this store to deterministic JSON.
    #[must_use]
    pub fn to_json(&self) -> String {
        frecency_io::encode_store(self.half_life_secs, &self.records)
    }

    /// Deserializes a store from JSON and validates all invariants.
    pub fn from_json(raw: &str) -> Result<Self, FrecencyIoError> {
        let (half_life_secs, records) = frecency_io::decode_store(raw)?;
        let store = Self {
            half_life_secs,
            records,
        };
        store.check_invariants()?;
        Ok(store)
    }

    /// Atomically writes this store as JSON to `path` (temp file + `sync_all` + rename).
    pub fn save_atomic(&self, path: &Path) -> Result<(), FrecencyIoError> {
        self.check_invariants()?;
        let json = self.to_json();
        frecency_io::write_atomic(path, &json)
    }

    /// Loads and validates a store from a JSON file at `path`.
    pub fn load(path: &Path) -> Result<Self, FrecencyIoError> {
        let raw = frecency_io::read_file(path)?;
        Self::from_json(&raw)
    }

    /// Verifies that all stored weights and configuration values are finite and non-negative.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(self.half_life_secs >= 1, "FrecencyStore", || {
            format!("half_life_secs must be >= 1, got {}", self.half_life_secs)
        })?;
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

#[derive(Default)]
struct FuzzyScratch {
    q_orig: Vec<char>,
    q_lower: Vec<char>,
    c_orig: Vec<char>,
    c_lower: Vec<char>,
    prev_row: Vec<i64>,
    curr_row: Vec<i64>,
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

    if trimmed.is_ascii() && candidate.is_ascii() {
        let mut q_lower_buf = [0_u8; STACK_DP_CAP];
        let mut c_lower_buf = [0_u8; STACK_DP_CAP];
        if trimmed.len() <= STACK_DP_CAP && candidate.len() <= STACK_DP_CAP {
            for (dst, &b) in q_lower_buf.iter_mut().zip(trimmed.as_bytes()) {
                *dst = b.to_ascii_lowercase();
            }
            for (dst, &b) in c_lower_buf.iter_mut().zip(candidate.as_bytes()) {
                *dst = b.to_ascii_lowercase();
            }
            return fuzzy_score_ascii_stack(
                trimmed.as_bytes(),
                &q_lower_buf[..trimmed.len()],
                candidate.as_bytes(),
                &c_lower_buf[..candidate.len()],
            );
        }
    }

    let q_lower = trimmed.to_lowercase();
    let c_lower = candidate.to_lowercase();
    let mut scratch = FuzzyScratch::default();
    fuzzy_score_unicode(trimmed, &q_lower, candidate, &c_lower, &mut scratch)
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
    rank_apps_top(query, apps, frecency, now_secs, apps.len())
}

pub(crate) fn rank_apps_top(
    query: &str,
    apps: &[AppEntry],
    frecency: &FrecencyStore,
    now_secs: u64,
    limit: usize,
) -> Vec<RankedApp> {
    if limit == 0 || apps.is_empty() {
        return Vec::new();
    }

    let trimmed = query.trim();
    let empty_query = trimmed.is_empty();
    let q_ascii = trimmed.is_ascii();
    let q_lower = if empty_query {
        String::new()
    } else if q_ascii {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_lowercase()
    };

    let mut scratch = FuzzyScratch::default();
    let mut scored: Vec<(usize, i64, f64)> = Vec::with_capacity(apps.len().min(limit * 4));

    for (idx, app) in apps.iter().enumerate() {
        let best_score = if empty_query {
            0
        } else {
            let name_score = score_prelowered(
                trimmed,
                &q_lower,
                q_ascii,
                &app.name,
                &app.name_lower,
                &mut scratch,
            );
            let mut keyword_best: Option<i64> = None;
            for kw in &app.keywords_lower {
                if let Some(s) = score_prelowered(trimmed, &q_lower, q_ascii, kw, kw, &mut scratch)
                {
                    let discounted = s - SCORE_KEYWORD_DISCOUNT;
                    keyword_best =
                        Some(keyword_best.map_or(discounted, |prev| prev.max(discounted)));
                }
            }
            let Some(score) = max_opt(name_score, keyword_best) else {
                continue;
            };
            score
        };

        scored.push((idx, best_score, frecency.score(&app.id, now_secs)));
    }

    scored.sort_by(|&(ai, ascore, afrec), &(bi, bscore, bfrec)| {
        bscore
            .cmp(&ascore)
            .then_with(|| bfrec.total_cmp(&afrec))
            .then_with(|| apps[ai].name_lower.cmp(&apps[bi].name_lower))
            .then_with(|| apps[ai].name.cmp(&apps[bi].name))
            .then_with(|| apps[ai].id.cmp(&apps[bi].id))
    });

    scored
        .into_iter()
        .take(limit)
        .filter_map(|(idx, fuzzy_score, frecency)| {
            apps.get(idx).map(|app| RankedApp {
                entry: app.clone(),
                fuzzy_score,
                frecency,
            })
        })
        .collect()
}

fn score_prelowered(
    q_orig: &str,
    q_lower: &str,
    q_ascii: bool,
    c_orig: &str,
    c_lower: &str,
    scratch: &mut FuzzyScratch,
) -> Option<i64> {
    if q_ascii && c_orig.is_ascii() && c_lower.is_ascii() {
        let qo = q_orig.as_bytes();
        let ql = q_lower.as_bytes();
        let co = c_orig.as_bytes();
        let cl = c_lower.as_bytes();
        if ql.len() > cl.len() || !is_subsequence(ql, cl) {
            return None;
        }
        if co.len() == cl.len() && co.len() <= STACK_DP_CAP {
            return fuzzy_score_ascii_stack(qo, ql, co, cl);
        }
    }
    fuzzy_score_unicode(q_orig, q_lower, c_orig, c_lower, scratch)
}

fn fuzzy_score_ascii_stack(
    q_orig: &[u8],
    q_lower: &[u8],
    c_orig: &[u8],
    c_lower: &[u8],
) -> Option<i64> {
    let c_len = c_lower.len();
    if q_lower.len() > c_len || !is_subsequence(q_lower, c_lower) {
        return None;
    }

    let mut prev_row = [NEG_INF; STACK_DP_CAP];
    let mut curr_row = [NEG_INF; STACK_DP_CAP];

    for (qi, (&ql, &qo)) in q_lower.iter().zip(q_orig.iter()).enumerate() {
        let row = &mut curr_row[..c_len];
        row.fill(NEG_INF);
        let mut best_gap = NEG_INF;

        for ci in 0..c_len {
            let cl = c_lower[ci];
            let co = c_orig[ci];
            if cl == ql {
                let boundary = ascii_boundary_bonus(c_orig, ci);
                let case_bonus = if co == qo { SCORE_EXACT_CASE } else { 0 };
                let score = if qi == 0 {
                    let prefix_bonus = if ci == 0 { SCORE_PREFIX_BONUS } else { 0 };
                    SCORE_BASE_MATCH + prefix_bonus + boundary + case_bonus
                        - (ci as i64) * SCORE_GAP_PENALTY
                } else {
                    let consec = ci
                        .checked_sub(1)
                        .and_then(|prev_ci| {
                            let v = prev_row[prev_ci];
                            (v != NEG_INF).then_some(v)
                        })
                        .map(|s| s + SCORE_BASE_MATCH + SCORE_CONSECUTIVE + boundary + case_bonus);
                    let gapped = (best_gap != NEG_INF)
                        .then_some(best_gap + SCORE_BASE_MATCH + boundary + case_bonus);
                    max_opt(consec, gapped).unwrap_or(NEG_INF)
                };
                row[ci] = score;
            }

            if qi > 0 {
                let decayed = if best_gap != NEG_INF {
                    best_gap - SCORE_GAP_PENALTY
                } else {
                    NEG_INF
                };
                let from_prev = prev_row[ci];
                best_gap = decayed.max(from_prev);
            }
        }

        std::mem::swap(&mut prev_row, &mut curr_row);
    }

    let best = prev_row[..c_len]
        .iter()
        .copied()
        .filter(|&v| v != NEG_INF)
        .max()?;
    let exact_bonus = if q_lower.len() == c_len {
        SCORE_EXACT_MATCH_BONUS
    } else {
        0
    };
    Some(best + exact_bonus - (c_len as i64))
}

fn fuzzy_score_unicode(
    q_orig: &str,
    q_lower: &str,
    c_orig: &str,
    c_lower: &str,
    scratch: &mut FuzzyScratch,
) -> Option<i64> {
    scratch.q_orig.clear();
    scratch.q_orig.extend(q_orig.chars());
    scratch.q_lower.clear();
    scratch.q_lower.extend(q_lower.chars());
    scratch.c_orig.clear();
    scratch.c_orig.extend(c_orig.chars());
    scratch.c_lower.clear();
    scratch.c_lower.extend(c_lower.chars());

    if scratch.q_lower.len() != scratch.q_orig.len()
        || scratch.c_lower.len() != scratch.c_orig.len()
    {
        scratch.q_lower.clear();
        scratch.q_lower.extend(
            scratch
                .q_orig
                .iter()
                .map(|&ch| ch.to_lowercase().next().unwrap_or(ch)),
        );
        scratch.c_lower.clear();
        scratch.c_lower.extend(
            scratch
                .c_orig
                .iter()
                .map(|&ch| ch.to_lowercase().next().unwrap_or(ch)),
        );
    }

    let c_len = scratch.c_lower.len();
    if scratch.q_lower.len() > c_len || !is_subsequence(&scratch.q_lower, &scratch.c_lower) {
        return None;
    }

    scratch.prev_row.clear();
    scratch.prev_row.resize(c_len, NEG_INF);
    scratch.curr_row.clear();
    scratch.curr_row.resize(c_len, NEG_INF);

    for (qi, (&ql, &qo)) in scratch
        .q_lower
        .iter()
        .zip(scratch.q_orig.iter())
        .enumerate()
    {
        scratch.curr_row.fill(NEG_INF);
        let mut best_gap = NEG_INF;

        for (ci, (&cl, &co)) in scratch
            .c_lower
            .iter()
            .zip(scratch.c_orig.iter())
            .enumerate()
        {
            if cl == ql {
                let boundary = char_boundary_bonus(&scratch.c_orig, ci);
                let case_bonus = if co == qo { SCORE_EXACT_CASE } else { 0 };
                let score = if qi == 0 {
                    let prefix_bonus = if ci == 0 { SCORE_PREFIX_BONUS } else { 0 };
                    SCORE_BASE_MATCH + prefix_bonus + boundary + case_bonus
                        - (ci as i64) * SCORE_GAP_PENALTY
                } else {
                    let consec = ci
                        .checked_sub(1)
                        .and_then(|prev_ci| {
                            scratch
                                .prev_row
                                .get(prev_ci)
                                .copied()
                                .filter(|&v| v != NEG_INF)
                        })
                        .map(|s| s + SCORE_BASE_MATCH + SCORE_CONSECUTIVE + boundary + case_bonus);
                    let gapped = (best_gap != NEG_INF)
                        .then_some(best_gap + SCORE_BASE_MATCH + boundary + case_bonus);
                    max_opt(consec, gapped).unwrap_or(NEG_INF)
                };
                if let Some(slot) = scratch.curr_row.get_mut(ci) {
                    *slot = score;
                }
            }

            if qi > 0 {
                let decayed = if best_gap != NEG_INF {
                    best_gap - SCORE_GAP_PENALTY
                } else {
                    NEG_INF
                };
                let from_prev = scratch.prev_row.get(ci).copied().unwrap_or(NEG_INF);
                best_gap = decayed.max(from_prev);
            }
        }

        std::mem::swap(&mut scratch.prev_row, &mut scratch.curr_row);
    }

    let best = scratch
        .prev_row
        .iter()
        .copied()
        .filter(|&v| v != NEG_INF)
        .max()?;
    let exact_bonus = if scratch.q_lower.len() == c_len {
        SCORE_EXACT_MATCH_BONUS
    } else {
        0
    };
    Some(best + exact_bonus - (c_len as i64))
}

fn is_subsequence<T: PartialEq>(needle: &[T], haystack: &[T]) -> bool {
    let mut needle_iter = needle.iter();
    let Some(mut target) = needle_iter.next() else {
        return true;
    };
    for item in haystack {
        if item == target {
            match needle_iter.next() {
                Some(next) => target = next,
                None => return true,
            }
        }
    }
    false
}

fn ascii_boundary_bonus(bytes: &[u8], idx: usize) -> i64 {
    let Some(prev) = idx.checked_sub(1).and_then(|p| bytes.get(p).copied()) else {
        return SCORE_WORD_BOUNDARY;
    };
    if is_word_separator(prev as char) {
        SCORE_WORD_BOUNDARY
    } else if prev.is_ascii_lowercase() && bytes.get(idx).is_some_and(u8::is_ascii_uppercase) {
        SCORE_CAMEL_BOUNDARY
    } else {
        0
    }
}

fn char_boundary_bonus(chars: &[char], idx: usize) -> i64 {
    let Some(prev) = idx.checked_sub(1).and_then(|p| chars.get(p).copied()) else {
        return SCORE_WORD_BOUNDARY;
    };
    if is_word_separator(prev) {
        SCORE_WORD_BOUNDARY
    } else if prev.is_lowercase() && chars.get(idx).is_some_and(|ch| ch.is_uppercase()) {
        SCORE_CAMEL_BOUNDARY
    } else {
        0
    }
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
