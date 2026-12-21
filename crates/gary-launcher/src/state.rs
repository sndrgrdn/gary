//! Explicit state machine driving the Gary launcher lifecycle, query editing, and effects.

use gary_types::{InvariantViolation, ensure};

use crate::convert::ConvertContext;
use crate::frecency::FrecencyStore;
use crate::fx::FxRates;
use crate::search::{
    AppEntry, BuiltInCommand, LauncherRow, MAX_VISIBLE_ROWS, search_rows_with_context,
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
    Dismiss,
    SetApps(Vec<AppEntry>),
    SetFxRates(FxRates),
    SetUtcOffset(i32),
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
    SelectIndex(usize),
    Submit,
    RevealSelected,
    CopySelected,
}

/// Side effects emitted as data by [`LauncherMachine::step`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherEffect {
    Show,
    Hide,
    CopyClipboard(String),
    LaunchApp { path: String, name: String },
    RevealInFinder(String),
    RunCommand(BuiltInCommand),
    SaveFrecency,
}

/// Pure, deterministic launcher state machine.
#[derive(Clone, Debug)]
pub struct LauncherMachine {
    phase: LauncherPhase,
    apps: Vec<AppEntry>,
    frecency: FrecencyStore,
    fx: FxRates,
    utc_offset_secs: i32,
}

impl LauncherMachine {
    /// Creates a new hidden launcher machine with the given initial app index and frecency store.
    #[must_use]
    pub fn new(apps: Vec<AppEntry>, frecency: FrecencyStore) -> Self {
        Self {
            phase: LauncherPhase::Hidden,
            apps,
            frecency,
            fx: FxRates::default(),
            utc_offset_secs: 0,
        }
    }

    /// Returns the current exchange rate cache used for currency conversions.
    #[must_use]
    pub fn fx(&self) -> &FxRates {
        &self.fx
    }

    /// Returns the UTC offset in seconds used for timestamp conversions.
    #[must_use]
    pub fn utc_offset_secs(&self) -> i32 {
        self.utc_offset_secs
    }

    /// Returns the current launcher phase.
    #[must_use]
    pub fn phase(&self) -> &LauncherPhase {
        &self.phase
    }

    /// Returns `true` when the launcher is open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        matches!(self.phase, LauncherPhase::Open { .. })
    }

    /// Returns the indexed apps.
    #[must_use]
    pub fn apps(&self) -> &[AppEntry] {
        &self.apps
    }

    /// Returns the frecency store owned by this machine.
    #[must_use]
    pub fn frecency(&self) -> &FrecencyStore {
        &self.frecency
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
        match results.get(*selected)? {
            LauncherRow::Math(_) => Some(CALC_ROW_KEY.to_owned()),
            LauncherRow::App(_) | LauncherRow::Command(_) => Some(result_row_key(*selected)),
        }
    }

    /// Drives one total transition and returns side effects as data.
    pub fn step(&mut self, event: LauncherEvent, now_secs: u64) -> Vec<LauncherEffect> {
        match event {
            LauncherEvent::Toggle => match &self.phase {
                LauncherPhase::Hidden => {
                    self.phase = fresh_open();
                    vec![LauncherEffect::Show]
                }
                LauncherPhase::Open { .. } => {
                    self.phase = LauncherPhase::Hidden;
                    vec![LauncherEffect::Hide]
                }
            },
            LauncherEvent::Open => match &self.phase {
                LauncherPhase::Hidden => {
                    self.phase = fresh_open();
                    vec![LauncherEffect::Show]
                }
                LauncherPhase::Open { .. } => Vec::new(),
            },
            LauncherEvent::Dismiss => match &self.phase {
                LauncherPhase::Hidden => Vec::new(),
                LauncherPhase::Open { .. } => {
                    self.phase = LauncherPhase::Hidden;
                    vec![LauncherEffect::Hide]
                }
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
                Vec::new()
            }
            LauncherEvent::SelectIndex(idx) => {
                let in_range = match &mut self.phase {
                    LauncherPhase::Hidden => false,
                    LauncherPhase::Open {
                        results, selected, ..
                    } => {
                        if idx < results.len() {
                            *selected = idx;
                            true
                        } else {
                            false
                        }
                    }
                };
                if in_range {
                    self.submit_open(now_secs)
                } else {
                    Vec::new()
                }
            }
            LauncherEvent::Submit => self.submit_open(now_secs),
            LauncherEvent::RevealSelected => {
                let path = match &self.phase {
                    LauncherPhase::Hidden => None,
                    LauncherPhase::Open {
                        results, selected, ..
                    } => match results.get(*selected) {
                        Some(LauncherRow::App(app)) => Some(app.path.clone()),
                        Some(LauncherRow::Math(_) | LauncherRow::Command(_)) | None => None,
                    },
                };
                if let Some(path) = path {
                    self.phase = LauncherPhase::Hidden;
                    vec![LauncherEffect::RevealInFinder(path), LauncherEffect::Hide]
                } else {
                    Vec::new()
                }
            }
            LauncherEvent::CopySelected => {
                let copied = match &self.phase {
                    LauncherPhase::Hidden => None,
                    LauncherPhase::Open {
                        results, selected, ..
                    } => match results.get(*selected) {
                        Some(LauncherRow::Math(math)) => Some(math.copy_value.clone()),
                        Some(LauncherRow::App(app)) => Some(app.path.clone()),
                        Some(LauncherRow::Command(cmd)) => Some(cmd.title().to_owned()),
                        None => None,
                    },
                };
                if let Some(value) = copied {
                    self.phase = LauncherPhase::Hidden;
                    vec![LauncherEffect::CopyClipboard(value), LauncherEffect::Hide]
                } else {
                    Vec::new()
                }
            }
        }
    }

    fn apply_query_change(
        &mut self,
        new_query: String,
        new_selection: QuerySelection,
        now_secs: u64,
    ) {
        let ctx = ConvertContext {
            now_unix: now_secs,
            utc_offset_secs: self.utc_offset_secs,
            fx: &self.fx,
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
            *results =
                search_rows_with_context(&new_query, &self.apps, &self.frecency, now_secs, &ctx);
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
        let ctx = ConvertContext {
            now_unix: now_secs,
            utc_offset_secs: self.utc_offset_secs,
            fx: &self.fx,
        };
        if let LauncherPhase::Open {
            query,
            selection,
            results,
            selected,
            confirming,
        } = &mut self.phase
            && mutate(query, selection)
        {
            *confirming = None;
            *selection = sanitize_selection(query, *selection);
            *results = search_rows_with_context(query, &self.apps, &self.frecency, now_secs, &ctx);
            *selected = 0;
        }
    }

    fn refresh_open_results(&mut self, now_secs: u64) {
        let ctx = ConvertContext {
            now_unix: now_secs,
            utc_offset_secs: self.utc_offset_secs,
            fx: &self.fx,
        };
        if let LauncherPhase::Open {
            query,
            results,
            selected,
            confirming,
            ..
        } = &mut self.phase
        {
            *results = search_rows_with_context(query, &self.apps, &self.frecency, now_secs, &ctx);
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

    fn submit_open(&mut self, now_secs: u64) -> Vec<LauncherEffect> {
        let row = match &self.phase {
            LauncherPhase::Hidden => return Vec::new(),
            LauncherPhase::Open {
                results,
                selected,
                confirming,
                ..
            } => {
                let Some(row) = results.get(*selected).cloned() else {
                    return Vec::new();
                };
                (row, *confirming)
            }
        };

        match row {
            (LauncherRow::Math(math), _) => {
                self.phase = LauncherPhase::Hidden;
                vec![
                    LauncherEffect::CopyClipboard(math.copy_value),
                    LauncherEffect::Hide,
                ]
            }
            (LauncherRow::App(app), _) => {
                self.frecency.record(&app.path, now_secs);
                self.phase = LauncherPhase::Hidden;
                vec![
                    LauncherEffect::SaveFrecency,
                    LauncherEffect::LaunchApp {
                        path: app.path,
                        name: app.name,
                    },
                    LauncherEffect::Hide,
                ]
            }
            (LauncherRow::Command(cmd), confirming) => {
                if cmd.needs_confirm() && confirming != Some(cmd) {
                    if let LauncherPhase::Open {
                        confirming: slot, ..
                    } = &mut self.phase
                    {
                        *slot = Some(cmd);
                    }
                    Vec::new()
                } else {
                    self.frecency.record(cmd.frecency_key(), now_secs);
                    self.phase = LauncherPhase::Hidden;
                    vec![
                        LauncherEffect::SaveFrecency,
                        LauncherEffect::RunCommand(cmd),
                        LauncherEffect::Hide,
                    ]
                }
            }
        }
    }

    /// Verifies phase bounds, UTF-8 selection boundaries, empty-query clearing, and confirmation invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.frecency.check_invariants()?;
        match &self.phase {
            LauncherPhase::Hidden => Ok(()),
            LauncherPhase::Open {
                query,
                selection,
                results,
                selected,
                confirming,
            } => {
                ensure(
                    query.chars().count() <= MAX_QUERY_CHARS,
                    "LauncherMachine",
                    || {
                        format!(
                            "query length {} chars exceeds {MAX_QUERY_CHARS}",
                            query.chars().count()
                        )
                    },
                )?;
                match selection {
                    QuerySelection::Caret(pos) => {
                        ensure(
                            *pos <= query.len() && query.is_char_boundary(*pos),
                            "LauncherMachine",
                            || {
                                format!(
                                    "caret {pos} is not a valid UTF-8 boundary for len {}",
                                    query.len()
                                )
                            },
                        )?;
                    }
                    QuerySelection::All => {
                        ensure(!query.is_empty(), "LauncherMachine", || {
                            "QuerySelection::All is invalid for empty query".to_owned()
                        })?;
                    }
                }
                ensure(results.len() <= MAX_VISIBLE_ROWS, "LauncherMachine", || {
                    format!(
                        "results length {} exceeds {MAX_VISIBLE_ROWS}",
                        results.len()
                    )
                })?;
                ensure(
                    !query.trim().is_empty() || results.is_empty(),
                    "LauncherMachine",
                    || "blank query produced non-empty results".to_owned(),
                )?;
                let selection_ok = if results.is_empty() {
                    *selected == 0
                } else {
                    *selected < results.len()
                };
                ensure(selection_ok, "LauncherMachine", || {
                    format!(
                        "selected index {selected} out of bounds for len {}",
                        results.len()
                    )
                })?;
                if let Some(cmd) = *confirming {
                    ensure(cmd.needs_confirm(), "LauncherMachine", || {
                        format!("non-destructive command {cmd:?} entered confirm state")
                    })?;
                    ensure(
                        results.get(*selected) == Some(&LauncherRow::Command(cmd)),
                        "LauncherMachine",
                        || format!("confirming {cmd:?} does not match selected row"),
                    )?;
                }
                Ok(())
            }
        }
    }
}

/// Clamps `byte_idx` down to the nearest valid UTF-8 char boundary inside `s`.
#[must_use]
pub(crate) fn clamp_char_boundary(s: &str, byte_idx: usize) -> usize {
    let mut idx = byte_idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

#[must_use]
pub(crate) fn truncate_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => s.get(..byte_idx).unwrap_or(s),
        None => s,
    }
}

fn prev_char_boundary(s: &str, pos: usize) -> usize {
    let clamped = clamp_char_boundary(s, pos);
    s.get(..clamped)
        .and_then(|prefix| prefix.char_indices().next_back().map(|(idx, _)| idx))
        .unwrap_or(0)
}

fn next_char_boundary(s: &str, pos: usize) -> usize {
    let clamped = clamp_char_boundary(s, pos);
    s.get(clamped..)
        .and_then(|suffix| suffix.chars().next().map(|ch| clamped + ch.len_utf8()))
        .unwrap_or(s.len())
}

fn prev_word_boundary(s: &str, pos: usize) -> usize {
    let clamped = clamp_char_boundary(s, pos);
    let Some(prefix) = s.get(..clamped) else {
        return 0;
    };
    let mut saw_non_space = false;
    for (idx, ch) in prefix.char_indices().rev() {
        if ch.is_whitespace() {
            if saw_non_space {
                return idx + ch.len_utf8();
            }
        } else {
            saw_non_space = true;
        }
    }
    0
}

fn delete_selection_or_range(
    query: &mut String,
    selection: &mut QuerySelection,
    range_for_caret: impl FnOnce(&str, usize) -> Option<(usize, usize, usize)>,
) -> bool {
    if query.is_empty() {
        *selection = QuerySelection::Caret(0);
        return false;
    }
    match *selection {
        QuerySelection::All => {
            query.clear();
            *selection = QuerySelection::Caret(0);
            true
        }
        QuerySelection::Caret(pos) => {
            let clamped = clamp_char_boundary(query, pos);
            let Some((start, end, next_caret)) = range_for_caret(query, clamped) else {
                return false;
            };
            query.drain(start..end);
            *selection = QuerySelection::Caret(next_caret);
            true
        }
    }
}

fn sanitize_selection(query: &str, selection: QuerySelection) -> QuerySelection {
    match selection {
        QuerySelection::All if !query.is_empty() => QuerySelection::All,
        QuerySelection::All => QuerySelection::Caret(0),
        QuerySelection::Caret(pos) => QuerySelection::Caret(clamp_char_boundary(query, pos)),
    }
}

fn fresh_open() -> LauncherPhase {
    LauncherPhase::Open {
        query: String::new(),
        selection: QuerySelection::Caret(0),
        results: Vec::new(),
        selected: 0,
        confirming: None,
    }
}

fn wrap_index(selected: usize, delta: i32, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let len_i64 = i64::try_from(len).unwrap_or(1);
    let sel_i64 = i64::try_from(selected).unwrap_or(0);
    let next = (sel_i64 + i64::from(delta)).rem_euclid(len_i64);
    usize::try_from(next).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::{
        LauncherEffect, LauncherEvent, LauncherMachine, LauncherPhase, MAX_QUERY_CHARS,
        QuerySelection,
    };
    use crate::frecency::FrecencyStore;
    use crate::fx::FxRates;
    use crate::search::{AppEntry, BuiltInCommand, LauncherRow};

    fn sample_fx() -> FxRates {
        FxRates::parse_frankfurter_json(
            r#"{"base":"EUR","rates":{"USD":1.10,"GBP":0.85,"JPY":165.0}}"#,
            1_000,
        )
        .expect("sample fx")
    }

    fn sample_apps() -> Vec<AppEntry> {
        vec![
            AppEntry {
                name: "Safari".to_owned(),
                path: "/Applications/Safari.app".to_owned(),
                bundle_id: Some("com.apple.Safari".to_owned()),
            },
            AppEntry {
                name: "Mail".to_owned(),
                path: "/Applications/Mail.app".to_owned(),
                bundle_id: Some("com.apple.mail".to_owned()),
            },
        ]
    }

    fn event_gen() -> Gen<LauncherEvent> {
        let queries = [
            "",
            "  ",
            "sa",
            "restart",
            "quit",
            "shut",
            "lock",
            "2+2",
            "100 usd to eur",
            "0 c to f",
            "café",
            "€10",
            "nope",
        ];
        let inserts = ["a", " ", "€", "é", "日", "to ", "c\nf", "😀"];
        gens::one_of(vec![
            gens::constant(LauncherEvent::Toggle),
            gens::constant(LauncherEvent::Open),
            gens::constant(LauncherEvent::Dismiss),
            gens::constant_from(queries).map(|q| LauncherEvent::SetQuery(q.to_owned())),
            gens::constant_from(inserts).map(|s| LauncherEvent::InsertText(s.to_owned())),
            gens::constant(LauncherEvent::Backspace),
            gens::constant(LauncherEvent::DeleteForward),
            gens::constant(LauncherEvent::DeleteWordBackward),
            gens::constant(LauncherEvent::ClearQuery),
            gens::constant(LauncherEvent::MoveCaretLeft),
            gens::constant(LauncherEvent::MoveCaretRight),
            gens::constant(LauncherEvent::MoveCaretHome),
            gens::constant(LauncherEvent::MoveCaretEnd),
            gens::constant(LauncherEvent::SelectAll),
            gens::i32_range(-10..=10).map(LauncherEvent::MoveSelection),
            gens::usize_range(0..=10).map(LauncherEvent::SelectIndex),
            gens::constant(LauncherEvent::Submit),
            gens::constant(LauncherEvent::RevealSelected),
            gens::constant(LauncherEvent::CopySelected),
            gens::bool().map(|empty| {
                LauncherEvent::SetApps(if empty { Vec::new() } else { sample_apps() })
            }),
            gens::bool().map(|has_fx| {
                LauncherEvent::SetFxRates(if has_fx {
                    sample_fx()
                } else {
                    FxRates::default()
                })
            }),
            gens::constant_from([-18_000, 0, 3_600, 32_400]).map(LauncherEvent::SetUtcOffset),
        ])
    }

    #[tear_pbt::test]
    fn random_event_sequences_preserve_all_invariants_and_confirm_gate() {
        property(gens::vec(event_gen(), 0..=80), |_cx, events| {
            let mut machine = LauncherMachine::new(sample_apps(), FrecencyStore::new());
            prop_assert!(machine.check_invariants().is_ok());

            for (step_idx, event) in events.into_iter().enumerate() {
                let was_confirming = match machine.phase() {
                    LauncherPhase::Hidden => None,
                    LauncherPhase::Open { confirming, .. } => *confirming,
                };
                let is_dismiss = matches!(event, LauncherEvent::Dismiss);
                let effects = machine.step(event, 1_000 + step_idx as u64);
                prop_assert!(machine.check_invariants().is_ok());

                if is_dismiss {
                    prop_assert!(!machine.is_open());
                }
                for effect in &effects {
                    if let LauncherEffect::RunCommand(cmd) = effect
                        && cmd.needs_confirm()
                    {
                        prop_assert_eq!(was_confirming, Some(*cmd));
                    }
                }
            }
        })
        .check();
    }

    #[derive(Clone, Debug)]
    enum EditOp {
        Insert(String),
        Backspace,
        DeleteForward,
        DeleteWordBackward,
        MoveLeft,
        MoveRight,
        MoveHome,
        MoveEnd,
        SelectAll,
        Clear,
    }

    #[derive(Clone, Copy, Debug)]
    enum RowKindProbe {
        Math,
        App,
        Command,
    }

    fn utf8_chunk_gen() -> Gen<String> {
        let chunks = [
            "a", " ", "café", "€", "日", "😀", "c\nf", "\r\t", "10", "word ",
        ];
        gens::vec(gens::constant_from(chunks), 0..=12).map(|parts| parts.concat())
    }

    fn edit_op_gen() -> Gen<EditOp> {
        gens::one_of(vec![
            utf8_chunk_gen().map(EditOp::Insert),
            gens::constant(EditOp::Backspace),
            gens::constant(EditOp::DeleteForward),
            gens::constant(EditOp::DeleteWordBackward),
            gens::constant(EditOp::MoveLeft),
            gens::constant(EditOp::MoveRight),
            gens::constant(EditOp::MoveHome),
            gens::constant(EditOp::MoveEnd),
            gens::constant(EditOp::SelectAll),
            gens::constant(EditOp::Clear),
        ])
    }

    #[tear_pbt::test]
    fn utf8_editing_and_copy_selected_work_across_row_kinds() {
        let seed_chunks = ["a", "é", "€", "日", "😀", " ", "x\ny"];
        let probe_gen =
            gens::constant_from([RowKindProbe::Math, RowKindProbe::App, RowKindProbe::Command]);
        property(
            gens::tuple((
                gens::constant_from(seed_chunks),
                gens::usize_range(0..=MAX_QUERY_CHARS + 120),
                gens::vec(edit_op_gen(), 1..=40),
                gens::constant_from(seed_chunks),
                probe_gen,
            )),
            |_cx, (seed_chunk, seed_reps, ops, extra_chunk, probe)| {
                let mut machine = LauncherMachine::new(sample_apps(), FrecencyStore::new());
                let _ = machine.step(LauncherEvent::Open, 100);

                let oversized_seed = seed_chunk.repeat(seed_reps);
                let _ = machine.step(LauncherEvent::SetQuery(oversized_seed.clone()), 101);
                prop_assert!(machine.check_invariants().is_ok());
                let want_seed_chars = oversized_seed.chars().count().min(MAX_QUERY_CHARS);
                prop_assert!(matches!(
                    machine.phase(),
                    LauncherPhase::Open { query, selection: QuerySelection::Caret(pos), .. }
                        if query.chars().count() == want_seed_chars
                            && *pos == query.len()
                            && query.is_char_boundary(*pos)
                ));

                if oversized_seed.chars().count() >= MAX_QUERY_CHARS {
                    let before_query = match machine.phase() {
                        LauncherPhase::Open { query, .. } => query.clone(),
                        LauncherPhase::Hidden => String::new(),
                    };
                    let _ = machine.step(LauncherEvent::InsertText(extra_chunk.to_owned()), 102);
                    prop_assert!(matches!(
                        machine.phase(),
                        LauncherPhase::Open { query, .. } if *query == before_query
                    ));
                }

                for (idx, op) in ops.into_iter().enumerate() {
                    let event = match op {
                        EditOp::Insert(text) => LauncherEvent::InsertText(text),
                        EditOp::Backspace => LauncherEvent::Backspace,
                        EditOp::DeleteForward => LauncherEvent::DeleteForward,
                        EditOp::DeleteWordBackward => LauncherEvent::DeleteWordBackward,
                        EditOp::MoveLeft => LauncherEvent::MoveCaretLeft,
                        EditOp::MoveRight => LauncherEvent::MoveCaretRight,
                        EditOp::MoveHome => LauncherEvent::MoveCaretHome,
                        EditOp::MoveEnd => LauncherEvent::MoveCaretEnd,
                        EditOp::SelectAll => LauncherEvent::SelectAll,
                        EditOp::Clear => LauncherEvent::ClearQuery,
                    };
                    let _ = machine.step(event, 110 + idx as u64);
                    prop_assert!(machine.check_invariants().is_ok());
                    if let LauncherPhase::Open {
                        query, selection, ..
                    } = machine.phase()
                    {
                        prop_assert!(query.chars().count() <= MAX_QUERY_CHARS);
                        match selection {
                            QuerySelection::Caret(pos) => {
                                prop_assert!(*pos <= query.len() && query.is_char_boundary(*pos));
                            }
                            QuerySelection::All => prop_assert!(!query.is_empty()),
                        }
                    }
                }

                let oversized_replace = extra_chunk.repeat(MAX_QUERY_CHARS + 32);
                let _ = machine.step(LauncherEvent::SelectAll, 300);
                let _ = machine.step(LauncherEvent::InsertText(oversized_replace.clone()), 301);
                prop_assert!(machine.check_invariants().is_ok());
                let want_rep_chars = oversized_replace
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .count()
                    .min(MAX_QUERY_CHARS);
                prop_assert!(matches!(
                    machine.phase(),
                    LauncherPhase::Open { query, .. } if query.chars().count() == want_rep_chars
                ));

                let (probe_query, want_copy) = match probe {
                    RowKindProbe::Math => ("2+2", "4"),
                    RowKindProbe::App => ("safari", "/Applications/Safari.app"),
                    RowKindProbe::Command => ("restart", "Restart"),
                };
                let _ = machine.step(LauncherEvent::SelectAll, 302);
                let _ = machine.step(LauncherEvent::InsertText(probe_query.to_owned()), 303);
                prop_assert_eq!(
                    machine.step(LauncherEvent::CopySelected, 304),
                    vec![
                        LauncherEffect::CopyClipboard(want_copy.to_owned()),
                        LauncherEffect::Hide,
                    ]
                );
                prop_assert!(!machine.is_open());
                prop_assert!(machine.check_invariants().is_ok());
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn destructive_commands_require_two_enters_and_dismiss_resets_state() {
        property(
            gens::constant_from([
                ("restart", BuiltInCommand::Restart),
                ("shut down", BuiltInCommand::ShutDown),
                ("quit gary", BuiltInCommand::QuitGary),
            ]),
            |_cx, (query, cmd)| {
                let mut machine = LauncherMachine::new(sample_apps(), FrecencyStore::new());
                prop_assert_eq!(
                    machine.step(LauncherEvent::Open, 100),
                    vec![LauncherEffect::Show]
                );
                prop_assert!(
                    machine
                        .step(LauncherEvent::SetQuery(query.to_owned()), 101)
                        .is_empty()
                );

                let first_submit = machine.step(LauncherEvent::Submit, 102);
                prop_assert!(first_submit.is_empty());
                prop_assert!(matches!(
                    machine.phase(),
                    LauncherPhase::Open { confirming: Some(c), .. } if *c == cmd
                ));

                let second_submit = machine.step(LauncherEvent::Submit, 103);
                prop_assert_eq!(
                    second_submit,
                    vec![
                        LauncherEffect::SaveFrecency,
                        LauncherEffect::RunCommand(cmd),
                        LauncherEffect::Hide,
                    ]
                );
                prop_assert!(!machine.is_open());

                machine.step(LauncherEvent::Open, 104);
                prop_assert!(matches!(
                    machine.phase(),
                    LauncherPhase::Open {
                        query,
                        selection: QuerySelection::Caret(0),
                        results,
                        selected: 0,
                        confirming: None
                    }
                        if query.is_empty() && results.is_empty()
                ));
                machine.step(LauncherEvent::SetQuery("safari".to_owned()), 105);
                prop_assert!(matches!(
                    machine.phase(),
                    LauncherPhase::Open { results, .. }
                        if matches!(results.first(), Some(LauncherRow::App(_)))
                ));
                prop_assert_eq!(
                    machine.step(LauncherEvent::RevealSelected, 106),
                    vec![
                        LauncherEffect::RevealInFinder("/Applications/Safari.app".to_owned()),
                        LauncherEffect::Hide,
                    ]
                );
                prop_assert!(!machine.is_open());
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn fx_rates_and_utc_offset_refresh_open_conversion_results() {
        property(gens::constant(()), |_cx, ()| {
            let mut machine = LauncherMachine::new(sample_apps(), FrecencyStore::new());
            machine.step(LauncherEvent::Open, 1_700_000_000);
            machine.step(LauncherEvent::SetQuery("110 usd to eur".to_owned()), 1_700_000_000);
            prop_assert!(matches!(
                machine.phase(),
                LauncherPhase::Open { results, .. } if results.is_empty()
            ));

            machine.step(LauncherEvent::SetFxRates(sample_fx()), 1_700_000_000);
            prop_assert!(matches!(
                machine.phase(),
                LauncherPhase::Open { results, .. }
                    if matches!(results.first(), Some(LauncherRow::Math(r)) if r.display == "100.00 EUR")
            ));

            machine.step(LauncherEvent::SetQuery("1700000000 to date".to_owned()), 1_700_000_000);
            prop_assert!(matches!(
                machine.phase(),
                LauncherPhase::Open { results, .. }
                    if matches!(results.first(), Some(LauncherRow::Math(r)) if r.display == "2023-11-14 22:13:20 UTC")
            ));

            machine.step(LauncherEvent::SetUtcOffset(3_600), 1_700_000_000);
            prop_assert!(matches!(
                machine.phase(),
                LauncherPhase::Open { results, .. }
                    if matches!(results.first(), Some(LauncherRow::Math(r)) if r.display == "2023-11-14 23:13:20 UTC+01:00")
            ));
            prop_assert!(machine.check_invariants().is_ok());
        })
        .check();
    }
}
