//! Embedded Unicode 17 Emoji & Symbols catalog, search, skin tones, and 8-column grid helpers.
//!
//! `crates/gary-launcher/data/emoji.json` is reused under the MIT License from
//! `typecraft-dev/oma-cast` (generated from Unicode `emoji-test.txt` 17.0).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use gary_types::{InvariantViolation, ensure};
use serde::{Deserialize, Serialize};

/// Number of columns displayed in the Emoji & Symbols grid.
pub const EMOJI_COLUMNS: usize = 8;

/// Maximum pinned emoji retained in [`EmojiPrefsStore`].
pub const MAX_EMOJI_PINNED: usize = 24;

/// Maximum recently used emoji retained in [`EmojiPrefsStore`].
pub const MAX_EMOJI_RECENT: usize = 16;

const RAW_EMOJI_JSON: &str = include_str!("../data/emoji.json");

/// Skin-tone modifier applied to toneable emoji.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkinTone {
    #[default]
    Default,
    Light,
    MediumLight,
    Medium,
    MediumDark,
    Dark,
}

impl SkinTone {
    /// Short display label for the search bar skin-tone pill.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Light => "Light",
            Self::MediumLight => "Med-Light",
            Self::Medium => "Medium",
            Self::MediumDark => "Med-Dark",
            Self::Dark => "Dark",
        }
    }

    /// Emoji swatch shown inside the tone selector pill.
    #[must_use]
    pub const fn swatch(self) -> &'static str {
        match self {
            Self::Default => "👋",
            Self::Light => "👋🏻",
            Self::MediumLight => "👋🏼",
            Self::Medium => "👋🏽",
            Self::MediumDark => "👋🏾",
            Self::Dark => "👋🏿",
        }
    }

    /// Unicode Fitzpatrick modifier character (empty for `Default`).
    #[must_use]
    pub const fn modifier(self) -> &'static str {
        match self {
            Self::Default => "",
            Self::Light => "\u{1F3FB}",
            Self::MediumLight => "\u{1F3FC}",
            Self::Medium => "\u{1F3FD}",
            Self::MediumDark => "\u{1F3FE}",
            Self::Dark => "\u{1F3FF}",
        }
    }

    /// Cycles to the next skin tone.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Default => Self::Light,
            Self::Light => Self::MediumLight,
            Self::MediumLight => Self::Medium,
            Self::Medium => Self::MediumDark,
            Self::MediumDark => Self::Dark,
            Self::Dark => Self::Default,
        }
    }
}

/// One emoji or Unicode symbol entry in [`EmojiCatalog`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmojiEntry {
    pub symbol: String,
    pub name: String,
    pub title: String,
    pub group_idx: usize,
    pub toneable: bool,
    pub keywords: String,
}

impl EmojiEntry {
    /// Returns the glyph with `tone` applied when this entry supports skin tones.
    #[must_use]
    pub fn render_with_tone(&self, tone: SkinTone) -> String {
        if !self.toneable {
            return self.symbol.clone();
        }
        apply_skin_tone(&self.symbol, tone)
    }
}

/// Applies a Fitzpatrick skin-tone modifier after the first scalar of `symbol`.
#[must_use]
pub fn apply_skin_tone(symbol: &str, tone: SkinTone) -> String {
    let modifier = tone.modifier();
    if modifier.is_empty() {
        return symbol.to_owned();
    }
    let mut chars = symbol.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let rest = chars
        .as_str()
        .strip_prefix('\u{FE0F}')
        .unwrap_or(chars.as_str());
    let mut out = String::with_capacity(symbol.len() + modifier.len());
    out.push(first);
    out.push_str(modifier);
    out.push_str(rest);
    out
}

/// Parsed emoji and symbol catalog.
#[derive(Clone, Debug)]
pub struct EmojiCatalog {
    pub groups: Vec<String>,
    pub entries: Vec<EmojiEntry>,
}

/// One visual section inside the Emoji & Symbols grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmojiSection {
    pub id: String,
    pub title: String,
    pub items: Vec<RenderedEmoji>,
}

/// One rendered emoji cell ready for display and insertion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedEmoji {
    pub base_symbol: String,
    pub display_symbol: String,
    pub title: String,
    pub pinned: bool,
}

/// Persistent emoji preferences (pinned, recently used, active skin tone).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EmojiPrefsStore {
    pub pinned: Vec<String>,
    pub recent: Vec<String>,
    pub skin_tone: SkinTone,
}

impl EmojiPrefsStore {
    /// Creates an empty emoji preferences store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Toggles pin status on `base_symbol`. Returns `true` if now pinned.
    pub fn toggle_pin(&mut self, base_symbol: &str) -> bool {
        if base_symbol.is_empty() {
            return false;
        }
        if let Some(pos) = self.pinned.iter().position(|s| s == base_symbol) {
            self.pinned.remove(pos);
            return false;
        }
        if self.pinned.len() >= MAX_EMOJI_PINNED {
            self.pinned.remove(0);
        }
        self.pinned.push(base_symbol.to_owned());
        true
    }

    /// Records usage of `base_symbol`, placing it at the front of `recent`.
    pub fn record_recent(&mut self, base_symbol: &str) {
        if base_symbol.is_empty() {
            return;
        }
        self.recent.retain(|s| s != base_symbol);
        self.recent.insert(0, base_symbol.to_owned());
        self.recent.truncate(MAX_EMOJI_RECENT);
    }

    /// Cycles the active skin tone.
    pub fn cycle_skin_tone(&mut self) -> SkinTone {
        self.skin_tone = self.skin_tone.next();
        self.skin_tone
    }

    /// Loads emoji preferences from JSON at `path`.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return Self::new();
        };
        let Ok(mut store) = serde_json::from_slice::<Self>(&bytes) else {
            return Self::new();
        };
        let mut seen = BTreeSet::new();
        store
            .pinned
            .retain(|s| !s.is_empty() && seen.insert(s.clone()));
        store.pinned.truncate(MAX_EMOJI_PINNED);
        seen.clear();
        store
            .recent
            .retain(|s| !s.is_empty() && seen.insert(s.clone()));
        store.recent.truncate(MAX_EMOJI_RECENT);
        store
    }

    /// Atomically saves emoji preferences to `path`.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        gary_config::atomic::write_json_atomic(path, self).map_err(|e| e.to_string())
    }

    /// Validates store capacity invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.pinned.len() <= MAX_EMOJI_PINNED,
            "EmojiPrefsStore",
            || {
                format!(
                    "pinned len {} exceeds {MAX_EMOJI_PINNED}",
                    self.pinned.len()
                )
            },
        )?;
        ensure(
            self.recent.len() <= MAX_EMOJI_RECENT,
            "EmojiPrefsStore",
            || {
                format!(
                    "recent len {} exceeds {MAX_EMOJI_RECENT}",
                    self.recent.len()
                )
            },
        )?;
        Ok(())
    }
}

#[derive(Deserialize)]
struct RawEmojiFile {
    groups: Vec<String>,
    emoji: Vec<(String, String, usize, u8)>,
}

const EXTRA_KEYWORDS: &[(&str, &str)] = &[
    ("😂", "lol laugh haha lmao crying funny"),
    ("🤣", "rofl haha funny floor"),
    ("❤️", "love heart red"),
    ("🔥", "fire lit hot flame"),
    ("🚀", "rocket ship launch deploy fast"),
    ("🚢", "ship boat deploy release"),
    ("✅", "check done yes ok tick"),
    ("❌", "cross no error cancel x"),
    ("👍", "thumbs up yes ok approve like"),
    ("👎", "thumbs down no dislike"),
    ("🎉", "tada party celebrate congrats"),
    ("👀", "eyes look watch review"),
    ("🧠", "brain think smart idea"),
    ("💯", "100 hundred perfect"),
    ("✨", "sparkles magic shiny clean"),
    ("💡", "idea bulb tip light"),
    ("⚡️", "zap lightning fast bolt"),
    ("🐛", "bug insect issue error"),
    ("🔧", "wrench fix tool config"),
    ("📌", "pin tack important"),
];

const UNICODE_SYMBOLS: &[(&str, &str, &str)] = &[
    ("→", "right arrow", "arrow next right"),
    ("←", "left arrow", "arrow prev back left"),
    ("↑", "up arrow", "arrow up"),
    ("↓", "down arrow", "arrow down"),
    ("⌘", "command key", "cmd mac apple key"),
    ("⌥", "option key", "alt opt mac key"),
    ("⇧", "shift key", "shift mac key"),
    ("⌃", "control key", "ctrl mac key"),
    ("↩", "return key", "enter return newline"),
    ("⇥", "tab key", "tab indent"),
    ("⎋", "escape key", "esc escape"),
    ("⌫", "backspace key", "delete backspace"),
    ("✓", "check mark", "check tick yes done"),
    ("✗", "ballot x", "cross x no"),
    ("•", "bullet", "dot bullet list"),
    ("·", "middle dot", "dot sep interpunct"),
    ("°", "degree sign", "deg temp angle"),
    ("±", "plus minus", "math plus minus"),
    ("×", "multiplication sign", "times multiply math"),
    ("÷", "division sign", "divide math"),
    ("≈", "almost equal", "approx math"),
    ("≠", "not equal", "neq math"),
    ("≤", "less than or equal", "lte math"),
    ("≥", "greater than or equal", "gte math"),
    ("∞", "infinity", "inf math"),
    ("€", "euro sign", "eur currency money"),
    ("£", "pound sign", "gbp currency money"),
    ("¥", "yen sign", "jpy cny currency money"),
    ("©", "copyright sign", "copyright c"),
    ("®", "registered sign", "registered r"),
    ("™", "trade mark", "tm trademark"),
    ("§", "section sign", "section legal"),
];

/// Returns the lazily parsed global Unicode 17 Emoji & Symbols catalog.
#[must_use]
pub fn emoji_catalog() -> &'static EmojiCatalog {
    static CATALOG: OnceLock<EmojiCatalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut groups = Vec::new();
        let mut entries = Vec::new();
        if let Ok(raw) = serde_json::from_str::<RawEmojiFile>(RAW_EMOJI_JSON) {
            groups = raw.groups;
            for (symbol, name, group_idx, tone_flag) in raw.emoji {
                let extra = EXTRA_KEYWORDS
                    .iter()
                    .find(|(sym, _)| {
                        *sym == symbol
                            || sym.replace('\u{FE0F}', "") == symbol.replace('\u{FE0F}', "")
                    })
                    .map_or("", |(_, kw)| *kw);
                let name_lower = name.to_lowercase();
                let keywords = if extra.is_empty() {
                    name_lower.clone()
                } else {
                    format!("{name_lower} {extra}")
                };
                let title = title_case(&name);
                entries.push(EmojiEntry {
                    symbol,
                    name: name_lower,
                    title,
                    group_idx,
                    toneable: tone_flag == 1,
                    keywords,
                });
            }
        }
        let symbols_group_idx = groups.len();
        groups.push("Symbols".to_owned());
        for &(sym, name, kw) in UNICODE_SYMBOLS {
            entries.push(EmojiEntry {
                symbol: sym.to_owned(),
                name: name.to_owned(),
                title: title_case(name),
                group_idx: symbols_group_idx,
                toneable: false,
                keywords: format!("{name} {kw}"),
            });
        }
        EmojiCatalog { groups, entries }
    })
}

/// Builds ordered grid sections for `query` and `prefs`.
#[must_use]
pub fn emoji_sections(query: &str, prefs: &EmojiPrefsStore) -> Vec<EmojiSection> {
    let catalog = emoji_catalog();
    let q_lower = query.trim().to_lowercase();
    let words: Vec<&str> = q_lower.split_whitespace().collect();
    let to_rendered = |e: &EmojiEntry| RenderedEmoji {
        base_symbol: e.symbol.clone(),
        display_symbol: e.render_with_tone(prefs.skin_tone),
        title: e.title.clone(),
        pinned: prefs.pinned.iter().any(|p| p == &e.symbol),
    };

    if !words.is_empty() {
        let mut hits: Vec<(u32, usize, usize, &EmojiEntry)> = Vec::new();
        for (idx, entry) in catalog.entries.iter().enumerate() {
            let score = emoji_match_score(entry, &words);
            if score > 0 {
                let rec = prefs
                    .recent
                    .iter()
                    .position(|r| r == &entry.symbol)
                    .unwrap_or(usize::MAX);
                hits.push((score, rec, idx, entry));
            }
        }
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let items: Vec<RenderedEmoji> = hits
            .into_iter()
            .take(64)
            .map(|(_, _, _, e)| to_rendered(e))
            .collect();
        return if items.is_empty() {
            Vec::new()
        } else {
            vec![EmojiSection {
                id: "results".to_owned(),
                title: "Results".to_owned(),
                items,
            }]
        };
    }

    let mut sections = Vec::new();
    let pinned_items: Vec<RenderedEmoji> = prefs
        .pinned
        .iter()
        .filter_map(|sym| catalog.entries.iter().find(|e| e.symbol == *sym))
        .map(to_rendered)
        .collect();
    if !pinned_items.is_empty() {
        sections.push(EmojiSection {
            id: "pinned".to_owned(),
            title: "Pinned".to_owned(),
            items: pinned_items,
        });
    }
    let recent_items: Vec<RenderedEmoji> = prefs
        .recent
        .iter()
        .filter(|sym| !prefs.pinned.iter().any(|p| p == *sym))
        .filter_map(|sym| catalog.entries.iter().find(|e| e.symbol == *sym))
        .take(MAX_EMOJI_RECENT)
        .map(to_rendered)
        .collect();
    if !recent_items.is_empty() {
        sections.push(EmojiSection {
            id: "recent".to_owned(),
            title: "Recently Used".to_owned(),
            items: recent_items,
        });
    }
    let mut grouped: Vec<Vec<RenderedEmoji>> = vec![Vec::new(); catalog.groups.len()];
    for entry in &catalog.entries {
        if let Some(bucket) = grouped.get_mut(entry.group_idx) {
            bucket.push(to_rendered(entry));
        }
    }
    for (group, items) in catalog.groups.iter().zip(grouped) {
        if !items.is_empty() {
            sections.push(EmojiSection {
                id: group.to_lowercase().replace(' ', "-"),
                title: group.clone(),
                items,
            });
        }
    }
    sections
}

/// Flattens all sections into a single linear vector for selection indexing.
#[must_use]
pub fn flatten_emoji_sections(sections: &[EmojiSection]) -> Vec<&RenderedEmoji> {
    let mut out = Vec::new();
    for sec in sections {
        for item in &sec.items {
            out.push(item);
        }
    }
    out
}

/// Moves a flat selection index by `(dx, dy)` inside an 8-column grid.
#[must_use]
pub fn move_emoji_selection(current: usize, dx: i32, dy: i32, total: usize) -> usize {
    if total == 0 {
        return 0;
    }
    let max_idx = total - 1;
    let cur = current.min(max_idx) as i32;
    let delta = dx + dy * (EMOJI_COLUMNS as i32);
    cur.saturating_add(delta).clamp(0, max_idx as i32) as usize
}

fn emoji_match_score(entry: &EmojiEntry, words: &[&str]) -> u32 {
    let name_lower = entry.name.as_str();
    let mut score = 0u32;
    for &w in words {
        if name_lower
            .split(|c: char| !c.is_alphanumeric())
            .any(|t| t == w)
        {
            score += 40;
        } else if entry
            .keywords
            .split(|c: char| !c.is_alphanumeric())
            .any(|t| t == w)
        {
            score += 30;
        } else if name_lower
            .split(|c: char| !c.is_alphanumeric())
            .any(|t| t.starts_with(w))
        {
            score += 20;
        } else if entry
            .keywords
            .split(|c: char| !c.is_alphanumeric())
            .any(|t| t.starts_with(w))
        {
            score += 10;
        } else {
            return 0;
        }
    }
    if words.len() == 1 && name_lower == words[0] {
        score += 100;
    }
    score
}

fn title_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut cap = true;
    for ch in name.chars() {
        if cap {
            for upper in ch.to_uppercase() {
                out.push(upper);
            }
            cap = false;
        } else {
            out.push(ch);
        }
        if matches!(ch, ' ' | ':' | '(' | '-') {
            cap = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::{
        EMOJI_COLUMNS, EmojiPrefsStore, SkinTone, apply_skin_tone, emoji_catalog, emoji_sections,
        flatten_emoji_sections, move_emoji_selection,
    };

    #[tear_pbt::test]
    fn emoji_catalog_search_tones_and_grid_navigation_hold() {
        property(gens::constant(()), |_cx, ()| {
            let catalog = emoji_catalog();
            prop_assert!(catalog.entries.len() > 1500);

            let mut prefs = EmojiPrefsStore::new();
            let lol = emoji_sections("lol", &prefs);
            let lol_flat = flatten_emoji_sections(&lol);
            prop_assert!(!lol_flat.is_empty());
            prop_assert_eq!(lol_flat.first().map(|e| e.base_symbol.as_str()), Some("😂"));

            let cmd_sym = emoji_sections("command", &prefs);
            prop_assert!(
                flatten_emoji_sections(&cmd_sym)
                    .iter()
                    .any(|e| e.base_symbol == "⌘")
            );

            prop_assert_eq!(apply_skin_tone("👋", SkinTone::Medium), "👋🏽");
            prop_assert_eq!(apply_skin_tone("👋", SkinTone::Default), "👋");

            prop_assert!(prefs.toggle_pin("🚀"));
            prefs.record_recent("🔥");
            prop_assert!(prefs.check_invariants().is_ok());
            let home = emoji_sections("", &prefs);
            prop_assert_eq!(home.first().map(|s| s.id.as_str()), Some("pinned"));
            prop_assert_eq!(home.get(1).map(|s| s.id.as_str()), Some("recent"));

            prop_assert_eq!(move_emoji_selection(0, 0, 1, 20), EMOJI_COLUMNS);
            prop_assert_eq!(move_emoji_selection(19, 1, 0, 20), 19);
            prop_assert_eq!(move_emoji_selection(0, -1, 0, 20), 0);
        })
        .check();
    }
}
