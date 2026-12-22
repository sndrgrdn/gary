//! Explicit state machine driving the Gary launcher lifecycle, query editing, sub-views, and effects.

mod editing;
mod root_ops;
mod subviews;
#[cfg(test)]
mod tests;

pub(crate) use editing::{clamp_char_boundary, truncate_chars};
pub use subviews::{meeting_open_url, schedule_events};

use gary_types::CalendarSnapshot;

use crate::calc_history::CalcHistoryStore;
use crate::convert::ConvertContext;
use crate::emoji::{EmojiPrefsStore, emoji_sections, flatten_emoji_sections, move_emoji_selection};
use crate::frecency::FrecencyStore;
use crate::fx::FxRates;
use crate::prefs::LauncherPrefsStore;
use crate::search::{AppEntry, BuiltInCommand, LauncherRow, search_rows_with_prefs};
use editing::{
    delete_selection_or_range, next_char_boundary, prev_char_boundary, prev_word_boundary,
    sanitize_selection, wrap_index,
};

/// Maximum number of Unicode scalar values permitted in the launcher query.
pub const MAX_QUERY_CHARS: usize = 512;

/// Stable Rune element key for the calculator/conversion result row.
pub const CALC_ROW_KEY: &str = "launcher.calc.row";

/// Stable Rune element key for a non-calculator result row at `idx`.
#[must_use]
pub fn result_row_key(idx: usize) -> String {
    format!("launcher.row.{idx}")
}

/// Active inline view rendered inside the open Launcher card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LauncherSubView {
    #[default]
    Root,
    Emoji,
    Schedule,
    CalcHistory,
}

/// Cursor or selection state for the launcher's single-line search query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuerySelection {
    /// Caret positioned at a valid UTF-8 byte boundary `<= query.len()`.
    Caret(usize),
    /// Entire non-empty query string is selected.
    All,
}

impl Default for QuerySelection {
    fn default() -> Self {
        Self::Caret(0)
    }
}

/// Visible phase of [`LauncherMachine`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherPhase {
    Hidden,
    Open {
        query: String,
        selection: QuerySelection,
        results: Vec<LauncherRow>,
        selected: usize,
        confirming: Option<BuiltInCommand>,
    },
}

/// Inputs handled by [`LauncherMachine::step`].
#[derive(Clone, Debug, PartialEq)]
pub enum LauncherEvent {
    Toggle,
    Open,
    OpenEmojiDirect,
    OpenScheduleDirect,
    Dismiss,
    SetApps(Vec<AppEntry>),
    SetFxRates(FxRates),
    SetUtcOffset(i32),
    SetCalendar(CalendarSnapshot),
    SetPrefs(LauncherPrefsStore),
    SetEmojiPrefs(EmojiPrefsStore),
    SetCalcHistory(CalcHistoryStore),
    SetQuery(String),
    InsertText(String),
    Backspace,
    DeleteForward,
    DeleteWordBackward,
    ClearQuery,
    MoveCaretLeft,
    MoveCaretRight,
    MoveCaretHome,
    MoveCaretEnd,
    SelectAll,
    MoveSelection(i32),
    MoveGrid(i32, i32),
    SelectIndex(usize),
    Submit,
    PasteSelected,
    RevealSelected,
    CopySelected,
    CopyFullMath,
    ToggleFavorite,
    TogglePinEmoji,
    CycleSkinTone,
    DeleteHistoryEntry,
    RequestCalendarAccess,
}

/// Side effects emitted as data by [`LauncherMachine::step`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherEffect {
    Show,
    Hide,
    CopyClipboard(String),
    PasteText(String),
    OpenUrl(String),
    RequestCalendarAccess,
    LaunchApp { path: String, name: String },
    RevealInFinder(String),
    RunCommand(BuiltInCommand),
    SaveFrecency,
    SavePrefs,
    SaveEmojiPrefs,
    SaveCalcHistory,
}

/// Pure, deterministic launcher state machine.
#[derive(Clone, Debug)]
pub struct LauncherMachine {
    phase: LauncherPhase,
    sub_view: LauncherSubView,
    sub_view_direct: bool,
    apps: Vec<AppEntry>,
    frecency: FrecencyStore,
    prefs: LauncherPrefsStore,
    emoji_prefs: EmojiPrefsStore,
    calc_history: CalcHistoryStore,
    calendar: CalendarSnapshot,
    fx: FxRates,
    utc_offset_secs: i32,
}

impl LauncherMachine {
    /// Creates a new hidden launcher machine with the given initial app index and frecency store.
    #[must_use]
    pub fn new(apps: Vec<AppEntry>, frecency: FrecencyStore) -> Self {
        Self {
            phase: LauncherPhase::Hidden,
            sub_view: LauncherSubView::Root,
            sub_view_direct: false,
            apps,
            frecency,
            prefs: LauncherPrefsStore::new(),
            emoji_prefs: EmojiPrefsStore::new(),
            calc_history: CalcHistoryStore::new(),
            calendar: CalendarSnapshot::default(),
            fx: FxRates::default(),
            utc_offset_secs: 0,
        }
    }

    #[must_use]
    pub fn fx(&self) -> &FxRates {
        &self.fx
    }
    #[must_use]
    pub fn utc_offset_secs(&self) -> i32 {
        self.utc_offset_secs
    }
    #[must_use]
    pub fn phase(&self) -> &LauncherPhase {
        &self.phase
    }
    #[must_use]
    pub const fn sub_view(&self) -> LauncherSubView {
        self.sub_view
    }
    #[must_use]
    pub fn is_open(&self) -> bool {
        matches!(self.phase, LauncherPhase::Open { .. })
    }
    #[must_use]
    pub fn apps(&self) -> &[AppEntry] {
        &self.apps
    }
    #[must_use]
    pub fn frecency(&self) -> &FrecencyStore {
        &self.frecency
    }
    #[must_use]
    pub fn prefs(&self) -> &LauncherPrefsStore {
        &self.prefs
    }
    #[must_use]
    pub fn emoji_prefs(&self) -> &EmojiPrefsStore {
        &self.emoji_prefs
    }
    #[must_use]
    pub fn calc_history(&self) -> &CalcHistoryStore {
        &self.calc_history
    }
    #[must_use]
    pub fn calendar(&self) -> &CalendarSnapshot {
        &self.calendar
    }

    /// Returns the stable Rune element key for the currently selected result row, if open.
    #[must_use]
    pub fn selected_row_key(&self) -> Option<String> {
        let LauncherPhase::Open {
            results, selected, ..
        } = &self.phase
        else {
            return None;
        };
        if self.sub_view != LauncherSubView::Root {
            return Some(format!("launcher.sub.row.{selected}"));
        }
        match results.get(*selected)? {
            LauncherRow::Math(_) => Some(CALC_ROW_KEY.to_owned()),
            LauncherRow::Meeting(_) | LauncherRow::App(_) | LauncherRow::Command(_) => {
                Some(result_row_key(*selected))
            }
        }
    }

    /// Drives one total transition and returns side effects as data.
    pub fn step(&mut self, event: LauncherEvent, now_secs: u64) -> Vec<LauncherEffect> {
        match event {
            LauncherEvent::Toggle => match &self.phase {
                LauncherPhase::Hidden => self.open_root(now_secs),
                LauncherPhase::Open { .. } => {
                    self.hide_reset();
                    vec![LauncherEffect::Hide]
                }
            },
            LauncherEvent::Open => match &self.phase {
                LauncherPhase::Hidden => self.open_root(now_secs),
                LauncherPhase::Open { .. } => Vec::new(),
            },
            LauncherEvent::OpenEmojiDirect => self.toggle_direct_subview(LauncherSubView::Emoji),
            LauncherEvent::OpenScheduleDirect => {
                self.toggle_direct_subview(LauncherSubView::Schedule)
            }
            LauncherEvent::Dismiss => match &self.phase {
                LauncherPhase::Hidden => Vec::new(),
                LauncherPhase::Open { .. } => self.back_or_dismiss(now_secs),
            },
            LauncherEvent::SetApps(apps) => {
                self.apps = apps;
                self.refresh_open_results(now_secs);
                Vec::new()
            }
            LauncherEvent::SetFxRates(fx) => {
                self.fx = fx;
                self.refresh_open_results(now_secs);
                Vec::new()
            }
            LauncherEvent::SetUtcOffset(offset_secs) => {
                self.utc_offset_secs = offset_secs;
                self.refresh_open_results(now_secs);
                Vec::new()
            }
            LauncherEvent::SetCalendar(calendar) => {
                self.calendar = calendar;
                self.refresh_open_results(now_secs);
                Vec::new()
            }
            LauncherEvent::SetPrefs(prefs) => {
                self.prefs = prefs;
                self.refresh_open_results(now_secs);
                Vec::new()
            }
            LauncherEvent::SetEmojiPrefs(emoji_prefs) => {
                self.emoji_prefs = emoji_prefs;
                Vec::new()
            }
            LauncherEvent::SetCalcHistory(history) => {
                self.calc_history = history;
                Vec::new()
            }
            LauncherEvent::SetQuery(mut new_query) => {
                let end = truncate_chars(&new_query, MAX_QUERY_CHARS).len();
                new_query.truncate(end);
                let selection = QuerySelection::Caret(new_query.len());
                self.apply_query_change(new_query, selection, now_secs);
                Vec::new()
            }
            LauncherEvent::InsertText(raw) => {
                self.edit_query(now_secs, |query, selection| {
                    let limit = match *selection {
                        QuerySelection::All => MAX_QUERY_CHARS,
                        QuerySelection::Caret(_) => {
                            MAX_QUERY_CHARS.saturating_sub(query.chars().count())
                        }
                    };
                    if limit == 0 {
                        return false;
                    }
                    let cleaned: String = raw
                        .chars()
                        .filter(|ch| !ch.is_control())
                        .take(limit)
                        .collect();
                    if cleaned.is_empty() {
                        return false;
                    }
                    match *selection {
                        QuerySelection::All => {
                            *query = cleaned;
                            *selection = QuerySelection::Caret(query.len());
                        }
                        QuerySelection::Caret(pos) => {
                            let at = clamp_char_boundary(query, pos);
                            query.insert_str(at, &cleaned);
                            *selection = QuerySelection::Caret(at + cleaned.len());
                        }
                    }
                    true
                });
                Vec::new()
            }
            LauncherEvent::Backspace => {
                self.edit_query(now_secs, |query, selection| {
                    delete_selection_or_range(query, selection, |q, pos| {
                        (pos > 0)
                            .then(|| (prev_char_boundary(q, pos), pos, prev_char_boundary(q, pos)))
                    })
                });
                Vec::new()
            }
            LauncherEvent::DeleteForward => {
                self.edit_query(now_secs, |query, selection| {
                    delete_selection_or_range(query, selection, |q, pos| {
                        (pos < q.len()).then(|| (pos, next_char_boundary(q, pos), pos))
                    })
                });
                Vec::new()
            }
            LauncherEvent::DeleteWordBackward => {
                self.edit_query(now_secs, |query, selection| {
                    delete_selection_or_range(query, selection, |q, pos| {
                        (pos > 0).then(|| {
                            let start = prev_word_boundary(q, pos);
                            (start, pos, start)
                        })
                    })
                });
                Vec::new()
            }
            LauncherEvent::ClearQuery => {
                self.edit_query(now_secs, |query, selection| {
                    *selection = QuerySelection::Caret(0);
                    if query.is_empty() {
                        false
                    } else {
                        query.clear();
                        true
                    }
                });
                Vec::new()
            }
            LauncherEvent::MoveCaretLeft => {
                if self.sub_view == LauncherSubView::Emoji {
                    return self.step(LauncherEvent::MoveGrid(-1, 0), now_secs);
                }
                if let LauncherPhase::Open {
                    query, selection, ..
                } = &mut self.phase
                {
                    *selection = match *selection {
                        QuerySelection::All => QuerySelection::Caret(0),
                        QuerySelection::Caret(pos) => {
                            QuerySelection::Caret(prev_char_boundary(query, pos))
                        }
                    };
                }
                Vec::new()
            }
            LauncherEvent::MoveCaretRight => {
                if self.sub_view == LauncherSubView::Emoji {
                    return self.step(LauncherEvent::MoveGrid(1, 0), now_secs);
                }
                if let LauncherPhase::Open {
                    query, selection, ..
                } = &mut self.phase
                {
                    *selection = match *selection {
                        QuerySelection::All => QuerySelection::Caret(query.len()),
                        QuerySelection::Caret(pos) => {
                            QuerySelection::Caret(next_char_boundary(query, pos))
                        }
                    };
                }
                Vec::new()
            }
            LauncherEvent::MoveCaretHome => {
                if let LauncherPhase::Open { selection, .. } = &mut self.phase {
                    *selection = QuerySelection::Caret(0);
                }
                Vec::new()
            }
            LauncherEvent::MoveCaretEnd => {
                if let LauncherPhase::Open {
                    query, selection, ..
                } = &mut self.phase
                {
                    *selection = QuerySelection::Caret(query.len());
                }
                Vec::new()
            }
            LauncherEvent::SelectAll => {
                if let LauncherPhase::Open {
                    query, selection, ..
                } = &mut self.phase
                {
                    *selection = if query.is_empty() {
                        QuerySelection::Caret(0)
                    } else {
                        QuerySelection::All
                    };
                }
                Vec::new()
            }
            LauncherEvent::MoveSelection(delta) => {
                match self.sub_view {
                    LauncherSubView::Emoji => {
                        return self.step(LauncherEvent::MoveGrid(0, delta), now_secs);
                    }
                    LauncherSubView::Schedule => {
                        if let LauncherPhase::Open {
                            query, selected, ..
                        } = &mut self.phase
                        {
                            let total =
                                schedule_events(&self.calendar.events, query, now_secs).len();
                            *selected = wrap_index(*selected, delta, total);
                        }
                    }
                    LauncherSubView::CalcHistory => {
                        if let LauncherPhase::Open {
                            query, selected, ..
                        } = &mut self.phase
                        {
                            let total = self.calc_history.filter(query).len();
                            *selected = wrap_index(*selected, delta, total);
                        }
                    }
                    LauncherSubView::Root => {
                        if let LauncherPhase::Open {
                            results,
                            selected,
                            confirming,
                            ..
                        } = &mut self.phase
                        {
                            *confirming = None;
                            *selected = wrap_index(*selected, delta, results.len());
                        }
                    }
                }
                Vec::new()
            }
            LauncherEvent::MoveGrid(dx, dy) => {
                if self.sub_view == LauncherSubView::Emoji
                    && let LauncherPhase::Open {
                        query, selected, ..
                    } = &mut self.phase
                {
                    let sections = emoji_sections(query, &self.emoji_prefs);
                    let total = flatten_emoji_sections(&sections).len();
                    *selected = move_emoji_selection(*selected, dx, dy, total);
                }
                Vec::new()
            }
            LauncherEvent::SelectIndex(idx) => {
                let in_range = match (&mut self.phase, self.sub_view) {
                    (LauncherPhase::Hidden, _) => false,
                    (
                        LauncherPhase::Open {
                            results, selected, ..
                        },
                        LauncherSubView::Root,
                    ) => {
                        if idx < results.len() {
                            *selected = idx;
                            true
                        } else {
                            false
                        }
                    }
                    (LauncherPhase::Open { selected, .. }, _) => {
                        *selected = idx;
                        true
                    }
                };
                if in_range {
                    self.submit_open(now_secs)
                } else {
                    Vec::new()
                }
            }
            LauncherEvent::Submit => self.submit_open(now_secs),
            LauncherEvent::PasteSelected => match self.sub_view {
                LauncherSubView::Emoji => self.submit_emoji(true),
                LauncherSubView::CalcHistory => self.submit_calc_history(true),
                LauncherSubView::Root => self.paste_selected_root(now_secs),
                LauncherSubView::Schedule => Vec::new(),
            },
            LauncherEvent::RevealSelected => {
                if self.sub_view != LauncherSubView::Root {
                    return self.step(LauncherEvent::PasteSelected, now_secs);
                }
                let path = match &self.phase {
                    LauncherPhase::Hidden => None,
                    LauncherPhase::Open {
                        results, selected, ..
                    } => match results.get(*selected) {
                        Some(LauncherRow::App(app)) => Some(app.path.clone()),
                        Some(LauncherRow::Math(_)) => {
                            return self.paste_selected_root(now_secs);
                        }
                        Some(LauncherRow::Meeting(_) | LauncherRow::Command(_)) | None => None,
                    },
                };
                if let Some(path) = path {
                    self.phase = LauncherPhase::Hidden;
                    vec![LauncherEffect::Hide, LauncherEffect::RevealInFinder(path)]
                } else {
                    Vec::new()
                }
            }
            LauncherEvent::CopySelected => match self.sub_view {
                LauncherSubView::Emoji => self.submit_emoji(false),
                LauncherSubView::Schedule => self.submit_schedule(true, now_secs),
                LauncherSubView::CalcHistory => self.submit_calc_history(false),
                LauncherSubView::Root => self.copy_selected_root(),
            },
            LauncherEvent::CopyFullMath => self.copy_full_math(),
            LauncherEvent::ToggleFavorite => self.toggle_favorite_selected(now_secs),
            LauncherEvent::TogglePinEmoji => self.toggle_pin_emoji(),
            LauncherEvent::CycleSkinTone => {
                if self.sub_view == LauncherSubView::Emoji {
                    let _ = self.emoji_prefs.cycle_skin_tone();
                    vec![LauncherEffect::SaveEmojiPrefs]
                } else {
                    Vec::new()
                }
            }
            LauncherEvent::DeleteHistoryEntry => {
                if self.sub_view == LauncherSubView::CalcHistory {
                    self.delete_selected_history()
                } else {
                    Vec::new()
                }
            }
            LauncherEvent::RequestCalendarAccess => {
                vec![LauncherEffect::RequestCalendarAccess]
            }
        }
    }

    pub(super) fn hide_reset(&mut self) {
        self.sub_view = LauncherSubView::Root;
        self.sub_view_direct = false;
        self.phase = LauncherPhase::Hidden;
    }

    fn toggle_direct_subview(&mut self, view: LauncherSubView) -> Vec<LauncherEffect> {
        if self.is_open() && self.sub_view == view && self.sub_view_direct {
            self.hide_reset();
            vec![LauncherEffect::Hide]
        } else {
            self.open_subview(view, true)
        }
    }

    fn search_root_rows(&self, query: &str, now_secs: u64) -> Vec<LauncherRow> {
        let ctx = ConvertContext {
            now_unix: now_secs,
            utc_offset_secs: self.utc_offset_secs,
            fx: &self.fx,
        };
        search_rows_with_prefs(
            query,
            &self.apps,
            &self.frecency,
            &self.prefs,
            &self.calendar,
            now_secs,
            &ctx,
        )
    }

    fn open_root(&mut self, now_secs: u64) -> Vec<LauncherEffect> {
        self.sub_view = LauncherSubView::Root;
        self.sub_view_direct = false;
        let results = self.search_root_rows("", now_secs);
        self.phase = LauncherPhase::Open {
            query: String::new(),
            selection: QuerySelection::Caret(0),
            results,
            selected: 0,
            confirming: None,
        };
        vec![LauncherEffect::Show]
    }

    fn apply_query_change(
        &mut self,
        new_query: String,
        new_selection: QuerySelection,
        now_secs: u64,
    ) {
        let next_results = if self.sub_view == LauncherSubView::Root {
            self.search_root_rows(&new_query, now_secs)
        } else {
            Vec::new()
        };
        if let LauncherPhase::Open {
            query,
            selection,
            results,
            selected,
            confirming,
        } = &mut self.phase
        {
            *confirming = None;
            *results = next_results;
            *query = new_query;
            *selection = sanitize_selection(query, new_selection);
            *selected = 0;
        }
    }

    fn edit_query(
        &mut self,
        now_secs: u64,
        mutate: impl FnOnce(&mut String, &mut QuerySelection) -> bool,
    ) {
        let sub_view = self.sub_view;
        let updated_query = if let LauncherPhase::Open {
            query,
            selection,
            selected,
            confirming,
            ..
        } = &mut self.phase
            && mutate(query, selection)
        {
            *confirming = None;
            *selection = sanitize_selection(query, *selection);
            *selected = 0;
            (sub_view == LauncherSubView::Root).then(|| query.clone())
        } else {
            None
        };
        if let Some(q) = updated_query {
            let next_results = self.search_root_rows(&q, now_secs);
            if let LauncherPhase::Open { results, .. } = &mut self.phase {
                *results = next_results;
            }
        }
    }

    fn refresh_open_results(&mut self, now_secs: u64) {
        if self.sub_view != LauncherSubView::Root {
            return;
        }
        let next_results = match &self.phase {
            LauncherPhase::Open { query, .. } => self.search_root_rows(query, now_secs),
            LauncherPhase::Hidden => return,
        };
        if let LauncherPhase::Open {
            results,
            selected,
            confirming,
            ..
        } = &mut self.phase
        {
            *results = next_results;
            *selected = if results.is_empty() {
                0
            } else {
                (*selected).min(results.len() - 1)
            };
            if let Some(cmd) = *confirming
                && results.get(*selected) != Some(&LauncherRow::Command(cmd))
            {
                *confirming = None;
            }
        }
    }
}
