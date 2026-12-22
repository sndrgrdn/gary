//! Persistent user launcher preferences: favorites, aliases, hidden items, and learned terms.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use gary_types::{InvariantViolation, ensure};
use serde::{Deserialize, Serialize};

/// Maximum pinned favorites retained in [`LauncherPrefsStore`].
pub const MAX_FAVORITES: usize = 16;

/// Maximum custom aliases retained in [`LauncherPrefsStore`].
pub const MAX_ALIASES: usize = 64;

/// Maximum learned query-to-item bindings retained in [`LauncherPrefsStore`].
pub const MAX_LEARNED_TERMS: usize = 256;

/// Recency window (17 days, matching Raycast/oma-cast) during which learned terms boost results.
pub const LEARNED_TERM_WINDOW_SECS: u64 = 1_468_800;

/// Score bonus applied when a query exactly matches a fresh learned binding.
pub const LEARNED_EXACT_BOOST: u32 = 120_000;

/// Score bonus applied when a query is a prefix of a fresh learned binding.
pub const LEARNED_PREFIX_BOOST: u32 = 18_000;

/// One learned query-to-item association.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LearnedTerm {
    pub key: String,
    pub count: u32,
    pub last_used_unix: u64,
}

/// Persistent user customization for the Launcher root search.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LauncherPrefsStore {
    pub favorites: Vec<String>,
    pub aliases: BTreeMap<String, String>,
    pub hidden: BTreeSet<String>,
    pub learned: BTreeMap<String, LearnedTerm>,
}

impl LauncherPrefsStore {
    /// Creates an empty preferences store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads preferences from JSON at `path`, falling back to defaults on missing or corrupt data.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return Self::new();
        };
        let Ok(mut store) = serde_json::from_slice::<Self>(&bytes) else {
            return Self::new();
        };
        store.sanitize();
        store
    }

    /// Atomically writes preferences to `path`.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        gary_config::atomic::write_json_atomic(path, self).map_err(|e| e.to_string())
    }

    /// Returns `true` when `key` is pinned as a favorite.
    #[must_use]
    pub fn is_favorite(&self, key: &str) -> bool {
        self.favorites.iter().any(|f| f == key)
    }

    /// Toggles favorite status for `key`. Returns `true` when now pinned.
    pub fn toggle_favorite(&mut self, key: &str) -> bool {
        if key.is_empty() {
            return false;
        }
        if let Some(pos) = self.favorites.iter().position(|f| f == key) {
            self.favorites.remove(pos);
            return false;
        }
        if self.favorites.len() >= MAX_FAVORITES {
            self.favorites.remove(0);
        }
        self.favorites.push(key.to_owned());
        true
    }

    /// Returns `true` when `key` is hidden from root search.
    #[must_use]
    pub fn is_hidden(&self, key: &str) -> bool {
        self.hidden.contains(key)
    }

    /// Hides or unhides `key` from root search.
    pub fn set_hidden(&mut self, key: &str, hide: bool) {
        if key.is_empty() {
            return;
        }
        if hide {
            self.hidden.insert(key.to_owned());
        } else {
            self.hidden.remove(key);
        }
    }

    /// Sets or removes a custom alias pointing to `key`.
    pub fn set_alias(&mut self, alias: &str, key: &str) {
        let norm = alias.trim().to_lowercase();
        if norm.is_empty() || key.is_empty() {
            return;
        }
        if !self.aliases.contains_key(&norm) && self.aliases.len() >= MAX_ALIASES {
            drop(self.aliases.pop_first());
        }
        self.aliases.insert(norm, key.to_owned());
    }

    /// Returns all aliases mapped to `key`.
    pub fn aliases_for<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.aliases
            .iter()
            .filter(move |(_, target)| target.as_str() == key)
            .map(|(alias, _)| alias.as_str())
    }

    /// Learns that `query` should resolve to `key` at `now_unix`.
    pub fn learn_term(&mut self, query: &str, key: &str, now_unix: u64) {
        let norm = query.trim().to_lowercase();
        if norm.is_empty() || norm.chars().count() > 64 || key.is_empty() {
            return;
        }
        if let Some(existing) = self.learned.get_mut(&norm) {
            if existing.key == key {
                existing.count = existing.count.saturating_add(1);
            } else {
                existing.key = key.to_owned();
                existing.count = 1;
            }
            existing.last_used_unix = existing.last_used_unix.max(now_unix);
        } else {
            self.learned.insert(
                norm,
                LearnedTerm {
                    key: key.to_owned(),
                    count: 1,
                    last_used_unix: now_unix,
                },
            );
        }
        self.evict_learned();
    }

    /// Returns the learned-term boost for `(query_lower, key)` at `now_unix`.
    #[must_use]
    pub fn learned_boost(&self, query_lower: &str, key: &str, now_unix: u64) -> u32 {
        if let Some(term) = self.learned.get(query_lower)
            && term.key == key
            && now_unix.saturating_sub(term.last_used_unix) <= LEARNED_TERM_WINDOW_SECS
        {
            return LEARNED_EXACT_BOOST;
        }
        if query_lower.len() >= 2 {
            let has_prefix = self.learned.iter().any(|(q, term)| {
                term.key == key
                    && q.starts_with(query_lower)
                    && now_unix.saturating_sub(term.last_used_unix) <= LEARNED_TERM_WINDOW_SECS
            });
            if has_prefix {
                return LEARNED_PREFIX_BOOST;
            }
        }
        0
    }

    /// Checks store size and key invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.favorites.len() <= MAX_FAVORITES,
            "LauncherPrefsStore",
            || {
                format!(
                    "favorites length {} exceeds {MAX_FAVORITES}",
                    self.favorites.len()
                )
            },
        )?;
        ensure(
            self.aliases.len() <= MAX_ALIASES,
            "LauncherPrefsStore",
            || {
                format!(
                    "aliases length {} exceeds {MAX_ALIASES}",
                    self.aliases.len()
                )
            },
        )?;
        ensure(
            self.learned.len() <= MAX_LEARNED_TERMS,
            "LauncherPrefsStore",
            || {
                format!(
                    "learned length {} exceeds {MAX_LEARNED_TERMS}",
                    self.learned.len()
                )
            },
        )?;
        Ok(())
    }

    fn sanitize(&mut self) {
        let mut seen = BTreeSet::new();
        self.favorites
            .retain(|k| !k.is_empty() && seen.insert(k.clone()));
        if self.favorites.len() > MAX_FAVORITES {
            self.favorites.truncate(MAX_FAVORITES);
        }
        self.aliases.retain(|a, k| !a.is_empty() && !k.is_empty());
        while self.aliases.len() > MAX_ALIASES {
            drop(self.aliases.pop_first());
        }
        self.hidden.retain(|k| !k.is_empty());
        self.learned
            .retain(|q, t| !q.is_empty() && !t.key.is_empty() && t.count > 0);
        self.evict_learned();
    }

    fn evict_learned(&mut self) {
        while self.learned.len() > MAX_LEARNED_TERMS {
            let victim = self
                .learned
                .iter()
                .min_by_key(|(q, t)| (t.last_used_unix, t.count, *q))
                .map(|(q, _)| q.clone());
            if let Some(k) = victim {
                self.learned.remove(&k);
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::{LEARNED_EXACT_BOOST, LEARNED_TERM_WINDOW_SECS, LauncherPrefsStore, MAX_FAVORITES};

    #[tear_pbt::test]
    fn prefs_favorites_aliases_hidden_and_learned_terms_work() {
        property(gens::constant(()), |_cx, ()| {
            let mut prefs = LauncherPrefsStore::new();
            for i in 0..(MAX_FAVORITES + 4) {
                let _ = prefs.toggle_favorite(&format!("/Applications/App{i}.app"));
            }
            prop_assert_eq!(prefs.favorites.len(), MAX_FAVORITES);
            prop_assert!(prefs.is_favorite("/Applications/App4.app"));
            prop_assert!(!prefs.is_favorite("/Applications/App0.app"));
            prop_assert!(!prefs.toggle_favorite("/Applications/App4.app"));

            prefs.set_alias("FF", "/Applications/Firefox.app");
            let aliases: Vec<&str> = prefs.aliases_for("/Applications/Firefox.app").collect();
            prop_assert_eq!(aliases, vec!["ff"]);

            prefs.set_hidden("cmd:sleep", true);
            prop_assert!(prefs.is_hidden("cmd:sleep"));
            prefs.set_hidden("cmd:sleep", false);
            prop_assert!(!prefs.is_hidden("cmd:sleep"));

            prefs.learn_term("ff", "/Applications/Firefox.app", 1_000);
            prop_assert_eq!(
                prefs.learned_boost("ff", "/Applications/Firefox.app", 1_500),
                LEARNED_EXACT_BOOST
            );
            prop_assert_eq!(
                prefs.learned_boost(
                    "ff",
                    "/Applications/Firefox.app",
                    1_000 + LEARNED_TERM_WINDOW_SECS + 1
                ),
                0
            );
            prop_assert!(prefs.check_invariants().is_ok());

            let dir = std::env::temp_dir().join(format!("gary-prefs-{}", std::process::id()));
            let path = dir.join("launcher.json");
            prop_assert!(prefs.save(&path).is_ok());
            let loaded = LauncherPrefsStore::load(&path);
            prop_assert_eq!(loaded, prefs);
            drop(std::fs::remove_dir_all(&dir));
        })
        .check();
    }
}
