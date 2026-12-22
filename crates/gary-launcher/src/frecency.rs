//! Bounded, deterministic frecency store persisted atomically as JSON.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_types::{InvariantViolation, ensure};
use serde::{Deserialize, Serialize};

/// Maximum number of entries retained in [`FrecencyStore`].
pub const MAX_FRECENCY_ENTRIES: usize = 512;

static NEXT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Usage count and last-used timestamp for one launcher item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrecencyEntry {
    pub count: u32,
    pub last_used_secs: u64,
}

/// Deterministic frecency table capped at [`MAX_FRECENCY_ENTRIES`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FrecencyStore {
    entries: BTreeMap<String, FrecencyEntry>,
}

impl FrecencyStore {
    /// Creates an empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the number of tracked keys.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no keys are tracked.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the raw entry for `key`, if present.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&FrecencyEntry> {
        self.entries.get(key)
    }

    /// Returns up to `limit` highest-scoring keys at `now_secs` in deterministic order.
    #[must_use]
    pub fn top_keys(&self, now_secs: u64, limit: usize) -> Vec<String> {
        let mut ranked: Vec<(&str, u32, u64)> = self
            .entries
            .iter()
            .map(|(k, v)| (k.as_str(), self.score(k, now_secs), v.last_used_secs))
            .collect();
        ranked.sort_by(|a, b| {
            Reverse((a.1, a.2))
                .cmp(&Reverse((b.1, b.2)))
                .then(a.0.cmp(b.0))
        });
        ranked
            .into_iter()
            .take(limit)
            .map(|(k, _, _)| k.to_owned())
            .collect()
    }

    /// Records one usage of `key` at `now_secs`, evicting the lowest-score entry if over cap.
    pub fn record(&mut self, key: &str, now_secs: u64) {
        if key.is_empty() {
            return;
        }
        if let Some(entry) = self.entries.get_mut(key) {
            entry.count = entry.count.saturating_add(1);
            entry.last_used_secs = entry.last_used_secs.max(now_secs);
        } else {
            self.entries.insert(
                key.to_owned(),
                FrecencyEntry {
                    count: 1,
                    last_used_secs: now_secs,
                },
            );
        }
        self.evict_excess(now_secs);
    }

    /// Returns the decayed integer frecency score for `key` at `now_secs`.
    #[must_use]
    pub fn score(&self, key: &str, now_secs: u64) -> u32 {
        let Some(entry) = self.entries.get(key) else {
            return 0;
        };
        entry_score(entry, now_secs)
    }

    /// Loads a store from JSON at `path`, returning an empty store on missing or corrupt data.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return Self::new();
        };
        let Ok(mut store) = serde_json::from_slice::<Self>(&bytes) else {
            return Self::new();
        };
        store.entries.retain(|k, v| !k.is_empty() && v.count > 0);
        let ref_secs = store
            .entries
            .values()
            .map(|e| e.last_used_secs)
            .max()
            .unwrap_or(0);
        store.evict_excess(ref_secs);
        store
    }

    /// Atomically persists the store as JSON to `path`, creating parent directories as needed.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        write_json_atomic(path, self, "frecency.json")
    }

    /// Verifies cap, non-empty key, and non-zero count invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.entries.len() <= MAX_FRECENCY_ENTRIES,
            "FrecencyStore",
            || {
                format!(
                    "entry count {} exceeds cap {MAX_FRECENCY_ENTRIES}",
                    self.entries.len()
                )
            },
        )?;
        for (key, entry) in &self.entries {
            ensure(!key.is_empty(), "FrecencyStore", || {
                "contains empty key".to_owned()
            })?;
            ensure(entry.count > 0, "FrecencyStore", || {
                format!("key {key:?} has zero count")
            })?;
        }
        Ok(())
    }

    fn evict_excess(&mut self, now_secs: u64) {
        while self.entries.len() > MAX_FRECENCY_ENTRIES {
            let victim = self
                .entries
                .iter()
                .min_by_key(|(key, entry)| {
                    (
                        entry_score(entry, now_secs),
                        entry.last_used_secs,
                        entry.count,
                        Reverse(key.as_str()),
                    )
                })
                .map(|(key, _)| key.clone());
            let Some(victim) = victim else {
                break;
            };
            self.entries.remove(&victim);
        }
    }
}

pub(crate) fn write_json_atomic<T: Serialize + ?Sized>(
    path: &Path,
    value: &T,
    default_name: &str,
) -> Result<(), String> {
    write_tmp_atomic(path, default_name, &mut |file| {
        serde_json::to_writer(file, value).map_err(|e| e.to_string())
    })
}

fn write_tmp_atomic(
    path: &Path,
    default_name: &str,
    write: &mut dyn FnMut(&mut fs::File) -> Result<(), String>,
) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    if !parent.as_os_str().is_empty() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(default_name);
    let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|e| e.to_string())?;
    let write_result = write(&mut file)
        .and_then(|()| file.flush().map_err(|e| e.to_string()))
        .and_then(|()| file.sync_all().map_err(|e| e.to_string()));
    if let Err(err) = write_result {
        drop(file);
        drop(fs::remove_file(&tmp_path));
        return Err(err);
    }
    drop(file);
    if let Err(err) = fs::rename(&tmp_path, path) {
        drop(fs::remove_file(&tmp_path));
        return Err(err.to_string());
    }
    Ok(())
}

fn entry_score(entry: &FrecencyEntry, now_secs: u64) -> u32 {
    let age = now_secs.saturating_sub(entry.last_used_secs);
    let weight = if age <= 3_600 {
        100
    } else if age <= 86_400 {
        70
    } else if age <= 604_800 {
        40
    } else if age <= 2_592_000 {
        20
    } else {
        10
    };
    entry.count.saturating_mul(weight)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use tear_pbt::prelude::*;

    use super::{FrecencyStore, MAX_FRECENCY_ENTRIES};

    static NEXT_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let seq = NEXT_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "gary-launcher-{label}-{}-{seq}",
                std::process::id()
            ));
            drop(fs::remove_dir_all(&dir));
            fs::create_dir_all(&dir).expect("create tempdir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            drop(fs::remove_dir_all(&self.0));
        }
    }

    #[tear_pbt::test]
    fn record_decay_and_cap_hold_under_arbitrary_sequences() {
        let keys = ["alpha", "beta", "gamma", ""];
        property(
            gens::vec(
                gens::tuple((gens::constant_from(keys), gens::u64_range(0..=5_000_000))),
                0..=80,
            ),
            |_cx, ops| {
                let mut store = FrecencyStore::new();
                for (key, ts) in ops {
                    store.record(key, ts);
                    prop_assert!(store.check_invariants().is_ok());
                    if key.is_empty() {
                        prop_assert_eq!(store.score(key, ts), 0);
                    } else {
                        prop_assert!(store.score(key, ts) > 0);
                    }
                }
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn cap_evicts_lowest_score_deterministically() {
        property(gens::u64_range(0..=5_000), |_cx, base_ts| {
            let mut capped = FrecencyStore::new();
            for i in 0..(MAX_FRECENCY_ENTRIES + 16) {
                capped.record(&format!("k{i:04}"), base_ts + i as u64);
            }
            prop_assert!(capped.check_invariants().is_ok());
            prop_assert_eq!(capped.len(), MAX_FRECENCY_ENTRIES);
            prop_assert_eq!(capped.score("k0000", base_ts + 1_000), 0);
            prop_assert!(
                capped.score(
                    &format!("k{:04}", MAX_FRECENCY_ENTRIES + 15),
                    base_ts + 1_000
                ) > 0
            );
        })
        .check();
    }

    #[tear_pbt::test]
    fn score_decays_monotonically_with_age() {
        property(
            gens::tuple((
                gens::u64_range(1..=100_000),
                gens::u64_range(0..=5_000_000),
                gens::u64_range(0..=5_000_000),
            )),
            |_cx, (used_at, d1, d2)| {
                let mut store = FrecencyStore::new();
                store.record("app", used_at);
                let (early, late) = if d1 <= d2 { (d1, d2) } else { (d2, d1) };
                prop_assert!(
                    store.score("app", used_at + early) >= store.score("app", used_at + late)
                );
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn atomic_save_load_roundtrips_and_recovers_from_corrupt_files() {
        property(
            gens::vec(
                gens::tuple((
                    gens::constant_from(["/Applications/Safari.app", "/Applications/Mail.app", "cmd:lock"]),
                    gens::u64_range(10..=1_000_000),
                )),
                0..=12,
            ),
            |_cx, ops| {
                let dir = TempDir::new("frecency");
                let path = dir.0.join("nested").join("frecency.json");
                prop_assert_eq!(FrecencyStore::load(&path), FrecencyStore::new());

                let mut store = FrecencyStore::new();
                for (key, ts) in ops {
                    store.record(key, ts);
                }
                store.save(&path).expect("save frecency");
                let loaded = FrecencyStore::load(&path);
                prop_assert_eq!(loaded, store);
                prop_assert!(loaded.check_invariants().is_ok());

                fs::write(&path, b"{not json").expect("write corrupt file");
                prop_assert_eq!(FrecencyStore::load(&path), FrecencyStore::new());

                fs::write(&path, br#"{"":{"count":3,"last_used_secs":1},"zero":{"count":0,"last_used_secs":1},"ok":{"count":2,"last_used_secs":5}}"#)
                    .expect("write dirty json");
                let sanitized = FrecencyStore::load(&path);
                prop_assert!(sanitized.check_invariants().is_ok());
                prop_assert_eq!(sanitized.len(), 1);
                prop_assert!(sanitized.get("ok").is_some());
            },
        )
        .check();
    }
}
