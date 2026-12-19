//! Explicit deterministic state machine for `gary-launcher`.
//!
//! Zero open/close animation states: `Toggle`/`Open` opens immediately and `Escape` (when query
//! is empty) or `Dismiss` closes immediately. Every transition is total over
//! `(LauncherPhase, LauncherEvent)` with no wildcard arms over internal enums.

use std::path::PathBuf;

use gary_types::{InvariantViolation, ensure};

use crate::calc::{self, CalcResult};
use crate::catalog::AppEntry;
use crate::ranker::{FrecencyStore, rank_apps_top};

/// Default maximum number of ranked application rows shown inside the scrollable viewport.
pub const DEFAULT_MAX_APP_RESULTS: usize = 32;

/// Stable Rune element key for the calculator result row.
pub const CALC_ROW_KEY: &str = "launcher.calc.row";

/// Stable Rune element key for the application result row at `idx`.
#[must_use]
pub fn app_row_key(idx: usize) -> String {
    format!("launcher.app.{idx}")
}

/// Cursor or selection state for the launcher's single-line search query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// One selectable item in the open launcher results list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResultItem {
    /// Instant arithmetic or unit conversion result (always placed at index 0 when present).
    Calc(CalcResult),
    /// Ranked application bundle.
    App(AppEntry),
}

/// Explicit visibility phase of the launcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherPhase {
    /// Launcher overlay is hidden; no query or selection state exists.
    Hidden,
    /// Launcher overlay is visible with an active query, caret/selection, selection index,
    /// and ranked results.
    Open {
        query: String,
        selection: QuerySelection,
        selected: usize,
        results: Vec<ResultItem>,
    },
}

/// Deterministic input events accepted by [`LauncherState::step`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherEvent {
    Toggle,
    Open,
    Escape,
    Dismiss,
    QueryChanged(String),
    QueryEdited {
        query: String,
        selection: QuerySelection,
    },
    SelectionChanged(QuerySelection),
    ArrowUp,
    ArrowDown,
    Activate,
    ActivateIndex(usize),
    CatalogUpdated(Vec<AppEntry>),
}

/// Effects returned by [`LauncherState::step`] for the host shell/binary to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherEffect {
    /// Requests a background catalog rescan when the launcher transitions from hidden to open.
    RescanCatalog,
    /// Launches an application bundle (via `garyd` `ActivateApp` when `bundle_id` is available
    /// and connected, or `/usr/bin/open` as fallback).
    LaunchApp {
        target: PathBuf,
        bundle_id: Option<String>,
    },
    /// Copies text to the macOS clipboard off the UI thread.
    CopyText { text: String },
}

/// Pure deterministic launcher coordinator owning [`LauncherPhase`], the app catalog,
/// and the [`FrecencyStore`].
#[derive(Debug, Clone)]
pub struct LauncherState {
    phase: LauncherPhase,
    catalog: Vec<AppEntry>,
    frecency: FrecencyStore,
    max_app_results: usize,
}

impl LauncherState {
    /// Creates a hidden launcher initialized with `catalog` and an empty [`FrecencyStore`].
    #[must_use]
    pub fn new(catalog: Vec<AppEntry>) -> Self {
        Self::with_frecency(catalog, FrecencyStore::default())
    }

    /// Creates a hidden launcher with an explicit [`FrecencyStore`].
    #[must_use]
    pub fn with_frecency(catalog: Vec<AppEntry>, frecency: FrecencyStore) -> Self {
        Self {
            phase: LauncherPhase::Hidden,
            catalog,
            frecency,
            max_app_results: DEFAULT_MAX_APP_RESULTS,
        }
    }

    /// Returns the current explicit visibility phase.
    #[must_use]
    pub const fn phase(&self) -> &LauncherPhase {
        &self.phase
    }

    /// Returns `true` when the launcher overlay is open.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        matches!(self.phase, LauncherPhase::Open { .. })
    }

    /// Returns the current application catalog.
    #[must_use]
    pub fn catalog(&self) -> &[AppEntry] {
        &self.catalog
    }

    /// Returns the frecency store tracking past launches.
    #[must_use]
    pub const fn frecency(&self) -> &FrecencyStore {
        &self.frecency
    }

    /// Returns the stable Rune element key for the currently selected result row, if open.
    #[must_use]
    pub fn selected_row_key(&self) -> Option<String> {
        let LauncherPhase::Open {
            selected, results, ..
        } = &self.phase
        else {
            return None;
        };
        match results.get(*selected)? {
            ResultItem::Calc(_) => Some(CALC_ROW_KEY.to_owned()),
            ResultItem::App(_) => Some(app_row_key(*selected)),
        }
    }

    /// Total state transition function. Pure and deterministic given `event` and `now_secs`.
    #[must_use]
    pub fn step(&mut self, event: LauncherEvent, now_secs: u64) -> Vec<LauncherEffect> {
        let current = std::mem::replace(&mut self.phase, LauncherPhase::Hidden);
        match (current, event) {
            (LauncherPhase::Hidden, LauncherEvent::Toggle | LauncherEvent::Open) => {
                let results = self.compute_results("", now_secs);
                self.phase = LauncherPhase::Open {
                    query: String::new(),
                    selection: QuerySelection::Caret(0),
                    selected: 0,
                    results,
                };
                vec![LauncherEffect::RescanCatalog]
            }
            (
                LauncherPhase::Hidden,
                LauncherEvent::Escape
                | LauncherEvent::Dismiss
                | LauncherEvent::QueryChanged(_)
                | LauncherEvent::QueryEdited { .. }
                | LauncherEvent::SelectionChanged(_)
                | LauncherEvent::ArrowUp
                | LauncherEvent::ArrowDown
                | LauncherEvent::Activate
                | LauncherEvent::ActivateIndex(_),
            ) => {
                self.phase = LauncherPhase::Hidden;
                Vec::new()
            }
            (LauncherPhase::Hidden, LauncherEvent::CatalogUpdated(apps)) => {
                self.catalog = apps;
                self.phase = LauncherPhase::Hidden;
                Vec::new()
            }

            (LauncherPhase::Open { .. }, LauncherEvent::Toggle | LauncherEvent::Dismiss) => {
                self.phase = LauncherPhase::Hidden;
                Vec::new()
            }
            (LauncherPhase::Open { query, .. }, LauncherEvent::Escape) => {
                if query.is_empty() {
                    self.phase = LauncherPhase::Hidden;
                } else {
                    let results = self.compute_results("", now_secs);
                    self.phase = LauncherPhase::Open {
                        query: String::new(),
                        selection: QuerySelection::Caret(0),
                        selected: 0,
                        results,
                    };
                }
                Vec::new()
            }
            (
                LauncherPhase::Open {
                    query,
                    selection,
                    selected,
                    results,
                },
                LauncherEvent::Open,
            ) => {
                self.phase = LauncherPhase::Open {
                    query,
                    selection,
                    selected,
                    results,
                };
                Vec::new()
            }
            (LauncherPhase::Open { .. }, LauncherEvent::QueryChanged(new_query)) => {
                let selection = QuerySelection::Caret(new_query.len());
                let results = self.compute_results(&new_query, now_secs);
                self.phase = LauncherPhase::Open {
                    query: new_query,
                    selection,
                    selected: 0,
                    results,
                };
                Vec::new()
            }
            (
                LauncherPhase::Open { .. },
                LauncherEvent::QueryEdited {
                    query: new_query,
                    selection,
                },
            ) => {
                let sanitized = sanitize_selection(&new_query, selection);
                let results = self.compute_results(&new_query, now_secs);
                self.phase = LauncherPhase::Open {
                    query: new_query,
                    selection: sanitized,
                    selected: 0,
                    results,
                };
                Vec::new()
            }
            (
                LauncherPhase::Open {
                    query,
                    selected,
                    results,
                    ..
                },
                LauncherEvent::SelectionChanged(selection),
            ) => {
                let sanitized = sanitize_selection(&query, selection);
                self.phase = LauncherPhase::Open {
                    query,
                    selection: sanitized,
                    selected,
                    results,
                };
                Vec::new()
            }
            (
                LauncherPhase::Open {
                    query,
                    selection,
                    selected,
                    results,
                },
                LauncherEvent::ArrowDown,
            ) => {
                let next_selected = if results.is_empty() {
                    0
                } else {
                    (selected + 1) % results.len()
                };
                self.phase = LauncherPhase::Open {
                    query,
                    selection,
                    selected: next_selected,
                    results,
                };
                Vec::new()
            }
            (
                LauncherPhase::Open {
                    query,
                    selection,
                    selected,
                    results,
                },
                LauncherEvent::ArrowUp,
            ) => {
                let next_selected = if results.is_empty() {
                    0
                } else if selected == 0 {
                    results.len() - 1
                } else {
                    selected - 1
                };
                self.phase = LauncherPhase::Open {
                    query,
                    selection,
                    selected: next_selected,
                    results,
                };
                Vec::new()
            }
            (
                LauncherPhase::Open {
                    query,
                    selection,
                    selected,
                    results,
                },
                LauncherEvent::Activate,
            ) => self.activate_at(query, selection, selected, results, selected, now_secs),
            (
                LauncherPhase::Open {
                    query,
                    selection,
                    selected,
                    results,
                },
                LauncherEvent::ActivateIndex(index),
            ) => self.activate_at(query, selection, selected, results, index, now_secs),
            (
                LauncherPhase::Open {
                    query,
                    selection,
                    selected,
                    ..
                },
                LauncherEvent::CatalogUpdated(apps),
            ) => {
                self.catalog = apps;
                let results = self.compute_results(&query, now_secs);
                let next_selected = if results.is_empty() {
                    0
                } else {
                    selected.min(results.len() - 1)
                };
                self.phase = LauncherPhase::Open {
                    query,
                    selection,
                    selected: next_selected,
                    results,
                };
                Vec::new()
            }
        }
    }

    fn activate_at(
        &mut self,
        query: String,
        selection: QuerySelection,
        selected: usize,
        results: Vec<ResultItem>,
        index: usize,
        now_secs: u64,
    ) -> Vec<LauncherEffect> {
        match results.get(index).cloned() {
            Some(ResultItem::App(app)) => {
                self.frecency.record_launch(&app.id, now_secs);
                self.phase = LauncherPhase::Hidden;
                vec![LauncherEffect::LaunchApp {
                    target: app.path,
                    bundle_id: app.bundle_id,
                }]
            }
            Some(ResultItem::Calc(calc_res)) => {
                self.phase = LauncherPhase::Hidden;
                vec![LauncherEffect::CopyText {
                    text: calc_res.value,
                }]
            }
            None => {
                self.phase = LauncherPhase::Open {
                    query,
                    selection,
                    selected,
                    results,
                };
                Vec::new()
            }
        }
    }

    /// Checks all state machine and frecency invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.frecency.check_invariants()?;

        match &self.phase {
            LauncherPhase::Hidden => Ok(()),
            LauncherPhase::Open {
                query,
                selection,
                selected,
                results,
            } => {
                match *selection {
                    QuerySelection::Caret(pos) => {
                        ensure(
                            pos <= query.len() && query.is_char_boundary(pos),
                            "LauncherState",
                            || {
                                format!(
                                    "caret {pos} is not a valid char boundary in query of len {}",
                                    query.len()
                                )
                            },
                        )?;
                    }
                    QuerySelection::All => {
                        ensure(!query.is_empty(), "LauncherState", || {
                            "QuerySelection::All is invalid for an empty query".to_owned()
                        })?;
                    }
                }

                if results.is_empty() {
                    ensure(*selected == 0, "LauncherState", || {
                        format!("empty results must have selected == 0, got {selected}")
                    })?;
                } else {
                    ensure(*selected < results.len(), "LauncherState", || {
                        format!(
                            "selected {selected} out of bounds for {} results",
                            results.len()
                        )
                    })?;
                }

                let calc_count = results
                    .iter()
                    .filter(|item| matches!(item, ResultItem::Calc(_)))
                    .count();
                ensure(calc_count <= 1, "LauncherState", || {
                    format!("expected at most 1 calculator result, got {calc_count}")
                })?;

                if calc_count == 1 {
                    ensure(
                        matches!(results.first(), Some(ResultItem::Calc(_))),
                        "LauncherState",
                        || "calculator result must appear at index 0".to_owned(),
                    )?;
                }

                let expected_calc = calc::evaluate(query).is_some();
                ensure((calc_count == 1) == expected_calc, "LauncherState", || {
                    format!(
                        "calculator presence ({}) disagrees with calc::evaluate for query {:?}",
                        calc_count == 1,
                        query
                    )
                })?;

                let app_count = results
                    .iter()
                    .filter(|item| matches!(item, ResultItem::App(_)))
                    .count();
                ensure(app_count <= self.max_app_results, "LauncherState", || {
                    format!(
                        "app result count {app_count} exceeds max {}",
                        self.max_app_results
                    )
                })?;

                Ok(())
            }
        }
    }

    fn compute_results(&self, query: &str, now_secs: u64) -> Vec<ResultItem> {
        let mut results = Vec::with_capacity(self.max_app_results + 1);
        if let Some(calc_res) = calc::evaluate(query) {
            results.push(ResultItem::Calc(calc_res));
        }

        let ranked = rank_apps_top(
            query,
            &self.catalog,
            &self.frecency,
            now_secs,
            self.max_app_results,
        );
        for item in ranked {
            results.push(ResultItem::App(item.entry));
        }
        results
    }
}

pub(crate) fn clamp_char_boundary(s: &str, pos: usize) -> usize {
    let mut clamped = pos.min(s.len());
    while clamped > 0 && !s.is_char_boundary(clamped) {
        clamped -= 1;
    }
    clamped
}

fn sanitize_selection(query: &str, selection: QuerySelection) -> QuerySelection {
    match selection {
        QuerySelection::All if query.is_empty() => QuerySelection::Caret(0),
        QuerySelection::All => QuerySelection::All,
        QuerySelection::Caret(pos) => QuerySelection::Caret(clamp_char_boundary(query, pos)),
    }
}
