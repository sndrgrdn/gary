//! Built-in commands, launcher row model, and deterministic fuzzy ranking.

use std::cmp::Reverse;

use serde::{Deserialize, Serialize};

use crate::convert::{ConvertContext, eval_conversion};
use crate::frecency::FrecencyStore;
use crate::fx::FxRates;
use crate::math::{MathResult, eval_math};

/// Maximum number of rows displayed by the launcher for any query.
pub const MAX_VISIBLE_ROWS: usize = 8;

const MAX_FRECENCY_BOOST: u32 = 5_000;

/// Built-in system and Gary commands exposed in launcher search.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum BuiltInCommand {
    LockScreen,
    Sleep,
    Restart,
    ShutDown,
    StayAwakeOff,
    StayAwakeSystem,
    StayAwakeDisplay,
    SwitchTheme,
    NextWallpaper,
    Equalizer,
    ReloadGary,
    QuitGary,
}

impl BuiltInCommand {
    /// All built-in commands in canonical order.
    pub const ALL: [Self; 12] = [
        Self::LockScreen,
        Self::Sleep,
        Self::Restart,
        Self::ShutDown,
        Self::StayAwakeOff,
        Self::StayAwakeSystem,
        Self::StayAwakeDisplay,
        Self::SwitchTheme,
        Self::NextWallpaper,
        Self::Equalizer,
        Self::ReloadGary,
        Self::QuitGary,
    ];

    /// Display title matched by search.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::LockScreen => "Lock Screen",
            Self::Sleep => "Sleep",
            Self::Restart => "Restart",
            Self::ShutDown => "Shut Down",
            Self::StayAwakeOff => "Stay Awake: Off",
            Self::StayAwakeSystem => "Stay Awake: System",
            Self::StayAwakeDisplay => "Stay Awake: Display",
            Self::SwitchTheme => "Switch Theme",
            Self::NextWallpaper => "Next Wallpaper",
            Self::Equalizer => "Equalizer",
            Self::ReloadGary => "Reload Gary",
            Self::QuitGary => "Quit Gary",
        }
    }

    /// Secondary description displayed beneath the command title.
    #[must_use]
    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::LockScreen => "Lock macOS session",
            Self::Sleep => "Put Mac to sleep",
            Self::Restart => "Restart this Mac",
            Self::ShutDown => "Shut down this Mac",
            Self::StayAwakeOff => "Allow normal sleep",
            Self::StayAwakeSystem => "Keep system awake",
            Self::StayAwakeDisplay => "Keep display awake",
            Self::SwitchTheme => "Switch theme",
            Self::NextWallpaper => "Next wallpaper",
            Self::Equalizer => "Sound presets and EQ",
            Self::ReloadGary => "Reload config",
            Self::QuitGary => "Quit Gary",
        }
    }

    /// Returns `true` for destructive commands requiring a second Enter to execute.
    #[must_use]
    pub const fn needs_confirm(self) -> bool {
        matches!(self, Self::Restart | Self::ShutDown | Self::QuitGary)
    }

    /// Confirmation text shown when awaiting a second Enter on a destructive command.
    #[must_use]
    pub const fn confirm_prompt(self) -> &'static str {
        match self {
            Self::LockScreen => "Press Enter to lock screen",
            Self::Sleep => "Press Enter to sleep",
            Self::Restart => "Press Enter again to restart",
            Self::ShutDown => "Press Enter again to shut down",
            Self::StayAwakeOff => "Press Enter to disable Stay Awake",
            Self::StayAwakeSystem => "Press Enter to keep system awake",
            Self::StayAwakeDisplay => "Press Enter to keep display awake",
            Self::SwitchTheme => "Press Enter to switch theme",
            Self::NextWallpaper => "Press Enter to cycle wallpaper",
            Self::Equalizer => "Press Enter to open Equalizer",
            Self::ReloadGary => "Press Enter to reload Gary",
            Self::QuitGary => "Press Enter again to quit Gary",
        }
    }

    /// Stable key used to record command usage in [`FrecencyStore`].
    #[must_use]
    pub const fn frecency_key(self) -> &'static str {
        match self {
            Self::LockScreen => "cmd:lock-screen",
            Self::Sleep => "cmd:sleep",
            Self::Restart => "cmd:restart",
            Self::ShutDown => "cmd:shut-down",
            Self::StayAwakeOff => "cmd:stay-awake-off",
            Self::StayAwakeSystem => "cmd:stay-awake-system",
            Self::StayAwakeDisplay => "cmd:stay-awake-display",
            Self::SwitchTheme => "cmd:switch-theme",
            Self::NextWallpaper => "cmd:next-wallpaper",
            Self::Equalizer => "cmd:equalizer",
            Self::ReloadGary => "cmd:reload-gary",
            Self::QuitGary => "cmd:quit-gary",
        }
    }
}

/// Application entry indexed by the launcher.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppEntry {
    pub name: String,
    pub path: String,
    pub bundle_id: Option<String>,
}

/// Single ranked row returned by [`search_rows`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherRow {
    Math(MathResult),
    App(AppEntry),
    Command(BuiltInCommand),
}

struct RankedRow<'a> {
    score: u32,
    lower_name: String,
    tie_key: &'a str,
    row: LauncherRow,
}

/// Ranks matching apps and built-in commands for `query`, pinning conversions or math at index 0.
#[must_use]
pub fn search_rows(
    query: &str,
    apps: &[AppEntry],
    frecency: &FrecencyStore,
    now_secs: u64,
) -> Vec<LauncherRow> {
    let empty_fx = FxRates::default();
    let ctx = ConvertContext {
        now_unix: now_secs,
        utc_offset_secs: 0,
        fx: &empty_fx,
    };
    search_rows_with_context(query, apps, frecency, now_secs, &ctx)
}

/// Ranks matching apps and built-in commands for `query` using `ctx` for smart conversions.
#[must_use]
pub fn search_rows_with_context(
    query: &str,
    apps: &[AppEntry],
    frecency: &FrecencyStore,
    now_secs: u64,
    ctx: &ConvertContext<'_>,
) -> Vec<LauncherRow> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let query_lower = trimmed.to_lowercase();
    let query_chars: Vec<char> = query_lower.chars().collect();
    let mut ranked = Vec::new();

    for app in apps {
        let name_lower = app.name.to_lowercase();
        if let Some(base) = fuzzy_score(&query_lower, &query_chars, &name_lower, &app.name) {
            let boost = frecency.score(&app.path, now_secs).min(MAX_FRECENCY_BOOST);
            ranked.push(RankedRow {
                score: base.saturating_add(boost),
                lower_name: name_lower,
                tie_key: app.path.as_str(),
                row: LauncherRow::App(app.clone()),
            });
        }
    }

    for cmd in BuiltInCommand::ALL {
        let title = cmd.title();
        let title_lower = title.to_lowercase();
        if let Some(base) = fuzzy_score(&query_lower, &query_chars, &title_lower, title) {
            let boost = frecency
                .score(cmd.frecency_key(), now_secs)
                .min(MAX_FRECENCY_BOOST);
            ranked.push(RankedRow {
                score: base.saturating_add(boost),
                lower_name: title_lower,
                tie_key: cmd.frecency_key(),
                row: LauncherRow::Command(cmd),
            });
        }
    }

    ranked.sort_by(|a, b| {
        Reverse(a.score)
            .cmp(&Reverse(b.score))
            .then_with(|| a.lower_name.cmp(&b.lower_name))
            .then_with(|| a.tie_key.cmp(b.tie_key))
    });

    let mut out = Vec::with_capacity(MAX_VISIBLE_ROWS);
    if let Some(res) = eval_conversion(trimmed, ctx).or_else(|| eval_math(trimmed)) {
        out.push(LauncherRow::Math(res));
    }
    let remaining = MAX_VISIBLE_ROWS.saturating_sub(out.len());
    for item in ranked.into_iter().take(remaining) {
        out.push(item.row);
    }
    out
}

fn fuzzy_score(
    query_lower: &str,
    query_chars: &[char],
    candidate_lower: &str,
    candidate_orig: &str,
) -> Option<u32> {
    if candidate_lower == query_lower {
        return Some(100_000);
    }

    let cand_len = u32::try_from(candidate_lower.chars().count()).unwrap_or(u32::MAX);
    let len_penalty = cand_len.min(500);

    if candidate_lower.starts_with(query_lower) {
        return Some(70_000_u32.saturating_sub(len_penalty));
    }

    let orig_chars: Vec<char> = candidate_orig.chars().collect();
    let lower_chars: Vec<char> = candidate_lower.chars().collect();
    let q_len = query_chars.len();

    if q_len <= lower_chars.len() {
        for start in 0..=(lower_chars.len() - q_len) {
            if is_word_boundary(&orig_chars, start)
                && lower_chars.get(start..start + q_len) == Some(query_chars)
            {
                let pos_penalty = u32::try_from(start).unwrap_or(500).min(500);
                return Some(
                    40_000_u32
                        .saturating_sub(pos_penalty)
                        .saturating_sub(len_penalty),
                );
            }
        }
    }

    if let Some(byte_idx) = candidate_lower.find(query_lower) {
        let pos_penalty = u32::try_from(byte_idx).unwrap_or(500).min(500);
        return Some(
            20_000_u32
                .saturating_sub(pos_penalty)
                .saturating_sub(len_penalty),
        );
    }

    let mut q_idx = 0usize;
    let mut prev_match: Option<usize> = None;
    let mut bonus = 0_u32;
    let mut gap_penalty = 0_u32;
    for (c_idx, &ch) in lower_chars.iter().enumerate() {
        let Some(&want) = query_chars.get(q_idx) else {
            break;
        };
        if ch == want {
            if is_word_boundary(&orig_chars, c_idx) {
                bonus = bonus.saturating_add(40);
            }
            if let Some(prev) = prev_match {
                let gap = c_idx.saturating_sub(prev + 1);
                if gap == 0 {
                    bonus = bonus.saturating_add(30);
                } else {
                    gap_penalty =
                        gap_penalty.saturating_add(u32::try_from(gap).unwrap_or(50).min(50));
                }
            }
            prev_match = Some(c_idx);
            q_idx += 1;
        }
    }

    if q_idx == q_len {
        let score = 5_000_u32
            .saturating_add(bonus)
            .saturating_sub(gap_penalty)
            .saturating_sub(len_penalty)
            .max(100);
        Some(score)
    } else {
        None
    }
}

fn is_word_boundary(chars: &[char], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let Some(&prev) = chars.get(idx - 1) else {
        return false;
    };
    let Some(&curr) = chars.get(idx) else {
        return false;
    };
    matches!(prev, ' ' | '-' | '_' | '.' | '/' | ':')
        || (prev.is_ascii_lowercase() && curr.is_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::{AppEntry, BuiltInCommand, LauncherRow, MAX_VISIBLE_ROWS, search_rows};
    use crate::frecency::FrecencyStore;

    fn app(name: &str, path: &str) -> AppEntry {
        AppEntry {
            name: name.to_owned(),
            path: path.to_owned(),
            bundle_id: None,
        }
    }

    fn sample_apps() -> Vec<AppEntry> {
        vec![
            app("Safari", "/Applications/Safari.app"),
            app("Slack", "/Applications/Slack.app"),
            app("Visual Studio Code", "/Applications/Visual Studio Code.app"),
            app("Code", "/Applications/Code.app"),
            app("Calendar", "/Applications/Calendar.app"),
            app("Calculator", "/Applications/Calculator.app"),
            app("Super App", "/Applications/Super App.app"),
            app("Sublime Text", "/Applications/Sublime Text.app"),
            app(
                "System Settings",
                "/System/Applications/System Settings.app",
            ),
            app(
                "System Information",
                "/System/Applications/System Information.app",
            ),
        ]
    }

    #[tear_pbt::test]
    fn search_is_deterministic_capped_and_empty_when_blank() {
        let queries = [
            "",
            "   ",
            "\t\n",
            "s",
            "sa",
            "code",
            "2+2",
            "15% of 240",
            "sleep",
            "awake",
            "zqxj",
        ];
        property(gens::constant_from(queries), |_cx, query| {
            let apps = sample_apps();
            let store = FrecencyStore::new();
            let first = search_rows(query, &apps, &store, 1_000);
            let mut reversed = apps;
            reversed.reverse();
            let second = search_rows(query, &reversed, &store, 1_000);

            prop_assert_eq!(&first, &second);
            prop_assert!(first.len() <= MAX_VISIBLE_ROWS);
            if query.trim().is_empty() {
                prop_assert!(first.is_empty());
            }
        })
        .check();
    }

    #[tear_pbt::test]
    fn math_pinning_frecency_boost_and_tier_ordering_hold() {
        property(gens::constant(()), |_cx, ()| {
            let apps = sample_apps();
            let mut store = FrecencyStore::new();

            let math_rows = search_rows("15% of 240", &apps, &store, 1_000);
            prop_assert!(matches!(
                math_rows.first(),
                Some(LauncherRow::Math(res)) if res.display == "36"
            ));

            let code_rows = search_rows("code", &apps, &store, 1_000);
            prop_assert_eq!(
                code_rows.first(),
                Some(&LauncherRow::App(app("Code", "/Applications/Code.app")))
            );

            for _ in 0..50 {
                store.record("/Applications/Slack.app", 1_000);
            }
            let sa_rows = search_rows("sa", &apps, &store, 1_000);
            prop_assert_eq!(
                sa_rows.first(),
                Some(&LauncherRow::App(app("Safari", "/Applications/Safari.app")))
            );

            let mut boost_store = FrecencyStore::new();
            boost_store.record("/Applications/Calculator.app", 1_000);
            let cal_rows = search_rows("cal", &apps, &boost_store, 1_000);
            prop_assert_eq!(
                cal_rows.first(),
                Some(&LauncherRow::App(app(
                    "Calculator",
                    "/Applications/Calculator.app"
                )))
            );

            let cmd_rows = search_rows("restart", &apps, &store, 1_000);
            prop_assert_eq!(
                cmd_rows.first(),
                Some(&LauncherRow::Command(BuiltInCommand::Restart))
            );
            prop_assert!(BuiltInCommand::Restart.needs_confirm());
            prop_assert!(BuiltInCommand::ShutDown.needs_confirm());
            prop_assert!(BuiltInCommand::QuitGary.needs_confirm());
            prop_assert!(!BuiltInCommand::LockScreen.needs_confirm());
            prop_assert!(!BuiltInCommand::Sleep.needs_confirm());
        })
        .check();
    }
}
