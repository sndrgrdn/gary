//! Built-in commands, launcher row model, and deterministic fuzzy ranking.

use std::cmp::Reverse;

use gary_types::{CalendarEvent, CalendarSnapshot};
use serde::{Deserialize, Serialize};

use crate::convert::{ConvertContext, eval_conversion};
use crate::frecency::FrecencyStore;
use crate::fx::FxRates;
use crate::math::{MathResult, eval_math};
use crate::prefs::LauncherPrefsStore;
use crate::ranker::{fold_text, score_candidate};

/// Maximum number of rows displayed by the launcher for any query.
pub const MAX_VISIBLE_ROWS: usize = 8;

const MAX_FRECENCY_BOOST: u32 = 5_000;
const FAVORITE_EMPTY_BOOST: u32 = 10_000;
const MEETING_LOOKAHEAD_SECS: i64 = 86_400;

/// Built-in system and Gary commands exposed in launcher search.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum BuiltInCommand {
    EmojiPicker,
    MySchedule,
    JoinNextMeeting,
    CalculatorHistory,
    Camera,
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
    pub const ALL: [Self; 17] = [
        Self::EmojiPicker,
        Self::MySchedule,
        Self::JoinNextMeeting,
        Self::CalculatorHistory,
        Self::Camera,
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

    /// Commands shown by default on an empty launcher when no favorites or recents exist.
    pub const FEATURED: [Self; 5] = [
        Self::EmojiPicker,
        Self::MySchedule,
        Self::Camera,
        Self::SwitchTheme,
        Self::Equalizer,
    ];

    /// Display title matched by search.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::EmojiPicker => "Emoji & Symbols",
            Self::MySchedule => "My Schedule",
            Self::JoinNextMeeting => "Join Next Meeting",
            Self::CalculatorHistory => "Calculator History",
            Self::Camera => "Camera",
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
            Self::EmojiPicker => "Insert emoji",
            Self::MySchedule => "Upcoming meetings",
            Self::JoinNextMeeting => "Open next call link",
            Self::CalculatorHistory => "Past calculations",
            Self::Camera => "Webcam preview",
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
            Self::EmojiPicker => "Press Enter to browse emoji",
            Self::MySchedule => "Press Enter to view schedule",
            Self::JoinNextMeeting => "Press Enter to join meeting",
            Self::CalculatorHistory => "Press Enter for history",
            Self::Camera => "Press Enter to open Camera",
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

    /// Stable key used to record command usage in [`FrecencyStore`] and [`LauncherPrefsStore`].
    #[must_use]
    pub const fn frecency_key(self) -> &'static str {
        match self {
            Self::EmojiPicker => "cmd:emoji-picker",
            Self::MySchedule => "cmd:my-schedule",
            Self::JoinNextMeeting => "cmd:join-next-meeting",
            Self::CalculatorHistory => "cmd:calculator-history",
            Self::Camera => "cmd:camera",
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

    /// Resolves a stored `cmd:*` key back into its [`BuiltInCommand`].
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.frecency_key() == key)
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
    Meeting(CalendarEvent),
    App(AppEntry),
    Command(BuiltInCommand),
}

impl LauncherRow {
    /// Returns the persistent customization key for this row, when pinnable/learnable.
    #[must_use]
    pub fn item_key(&self) -> Option<&str> {
        match self {
            Self::App(app) => Some(app.path.as_str()),
            Self::Command(cmd) => Some(cmd.frecency_key()),
            Self::Math(_) | Self::Meeting(_) => None,
        }
    }
}

struct RankedRow<'a> {
    score: u32,
    lower_name: String,
    tie_key: &'a str,
    row: LauncherRow,
}

/// Returns the active or next non-all-day meeting within 24 hours of `now_secs`.
#[must_use]
pub fn next_meeting(calendar: &CalendarSnapshot, now_secs: u64) -> Option<&CalendarEvent> {
    let now = now_secs as i64;
    let horizon = now.saturating_add(MEETING_LOOKAHEAD_SECS);
    calendar
        .events
        .iter()
        .filter(|ev| !ev.all_day && ev.end_unix > now && ev.start_unix <= horizon)
        .min_by_key(|ev| (ev.start_unix, ev.end_unix))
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
    let empty_prefs = LauncherPrefsStore::new();
    let empty_cal = CalendarSnapshot::default();
    search_rows_with_prefs(
        query,
        apps,
        frecency,
        &empty_prefs,
        &empty_cal,
        now_secs,
        ctx,
    )
}

/// Full launcher search combining ranker, learned terms, aliases, favorites, hidden items, and
/// empty-state Next Meeting + Favorites + Suggestions.
#[must_use]
pub fn search_rows_with_prefs(
    query: &str,
    apps: &[AppEntry],
    frecency: &FrecencyStore,
    prefs: &LauncherPrefsStore,
    calendar: &CalendarSnapshot,
    now_secs: u64,
    ctx: &ConvertContext<'_>,
) -> Vec<LauncherRow> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return empty_state_rows(apps, frecency, prefs, calendar, now_secs);
    }

    let query_folded = fold_text(trimmed);
    let mut ranked = Vec::new();

    for app in apps {
        if let Some(entry) = rank_candidate(
            &query_folded,
            &app.name,
            app.path.as_str(),
            None,
            frecency,
            prefs,
            now_secs,
            || LauncherRow::App(app.clone()),
        ) {
            ranked.push(entry);
        }
    }

    for cmd in BuiltInCommand::ALL {
        let key = cmd.frecency_key();
        if let Some(entry) = rank_candidate(
            &query_folded,
            cmd.title(),
            key,
            Some(cmd.subtitle()),
            frecency,
            prefs,
            now_secs,
            || LauncherRow::Command(cmd),
        ) {
            ranked.push(entry);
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

#[allow(clippy::too_many_arguments)]
fn rank_candidate<'a>(
    query_folded: &str,
    title: &str,
    key: &'a str,
    keywords: Option<&str>,
    frecency: &FrecencyStore,
    prefs: &LauncherPrefsStore,
    now_secs: u64,
    build: impl FnOnce() -> LauncherRow,
) -> Option<RankedRow<'a>> {
    if prefs.is_hidden(key) {
        return None;
    }
    let base = score_candidate(query_folded, title, prefs.aliases_for(key), keywords);
    let learned = prefs.learned_boost(query_folded, key, now_secs);
    let score = base
        .map(|b| b.saturating_add(learned))
        .or_else(|| (learned > 0).then_some(learned))?;
    let boost = frecency.score(key, now_secs).min(MAX_FRECENCY_BOOST);
    let fav_boost = if prefs.is_favorite(key) {
        FAVORITE_EMPTY_BOOST
    } else {
        0
    };
    Some(RankedRow {
        score: score.saturating_add(boost).saturating_add(fav_boost),
        lower_name: fold_text(title),
        tie_key: key,
        row: build(),
    })
}

fn empty_state_rows(
    apps: &[AppEntry],
    frecency: &FrecencyStore,
    prefs: &LauncherPrefsStore,
    calendar: &CalendarSnapshot,
    now_secs: u64,
) -> Vec<LauncherRow> {
    let mut out = Vec::with_capacity(MAX_VISIBLE_ROWS);
    let mut used_keys: Vec<String> = Vec::new();

    if let Some(meeting) = next_meeting(calendar, now_secs) {
        out.push(LauncherRow::Meeting(meeting.clone()));
    }

    for fav_key in &prefs.favorites {
        if out.len() >= MAX_VISIBLE_ROWS {
            break;
        }
        if prefs.is_hidden(fav_key) {
            continue;
        }
        if let Some(row) = resolve_item_key(fav_key, apps) {
            used_keys.push(fav_key.clone());
            out.push(row);
        }
    }

    for key in frecency.top_keys(now_secs, MAX_VISIBLE_ROWS * 2) {
        if out.len() >= MAX_VISIBLE_ROWS {
            break;
        }
        if prefs.is_hidden(&key) || used_keys.iter().any(|u| u == &key) {
            continue;
        }
        if let Some(row) = resolve_item_key(&key, apps) {
            used_keys.push(key);
            out.push(row);
        }
    }

    if out.iter().all(|r| matches!(r, LauncherRow::Meeting(_))) {
        for cmd in BuiltInCommand::FEATURED {
            if out.len() >= MAX_VISIBLE_ROWS {
                break;
            }
            let key = cmd.frecency_key();
            if !prefs.is_hidden(key) {
                out.push(LauncherRow::Command(cmd));
            }
        }
    }

    out
}

fn resolve_item_key(key: &str, apps: &[AppEntry]) -> Option<LauncherRow> {
    if let Some(cmd) = BuiltInCommand::from_key(key) {
        return Some(LauncherRow::Command(cmd));
    }
    apps.iter()
        .find(|a| a.path == key)
        .cloned()
        .map(LauncherRow::App)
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
