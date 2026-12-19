//! Explicit deterministic state machine for `gary-launcher`.
//!
//! Zero open/close animation states: `Toggle`/`Open` opens immediately and `Escape`/`Dismiss`
//! closes immediately. Every transition is total over `(LauncherPhase, LauncherEvent)` with no
//! wildcard arms over internal enums.

use std::path::PathBuf;

use gary_types::{InvariantViolation, ensure};

use crate::calc::{self, CalcResult};
use crate::catalog::AppEntry;
use crate::ranker::{FrecencyStore, rank_apps};

/// Default maximum number of ranked application rows shown at once.
pub const DEFAULT_MAX_APP_RESULTS: usize = 8;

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
    /// Launcher overlay is visible with an active query, selection index, and ranked results.
    Open {
        query: String,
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
    ArrowUp,
    ArrowDown,
    Activate,
    CatalogUpdated(Vec<AppEntry>),
}

/// Effects returned by [`LauncherState::step`] for the host shell/binary to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherEffect {
    ShowWindow,
    HideWindow,
    LaunchApp { target: PathBuf },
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

    /// Total state transition function. Pure and deterministic given `event` and `now_secs`.
    #[must_use]
    pub fn step(&mut self, event: LauncherEvent, now_secs: u64) -> Vec<LauncherEffect> {
        let current = std::mem::replace(&mut self.phase, LauncherPhase::Hidden);
        match (current, event) {
            (LauncherPhase::Hidden, LauncherEvent::Toggle | LauncherEvent::Open) => {
                let results = self.compute_results("", now_secs);
                self.phase = LauncherPhase::Open {
                    query: String::new(),
                    selected: 0,
                    results,
                };
                vec![LauncherEffect::ShowWindow]
            }
            (
                LauncherPhase::Hidden,
                LauncherEvent::Escape
                | LauncherEvent::Dismiss
                | LauncherEvent::QueryChanged(_)
                | LauncherEvent::ArrowUp
                | LauncherEvent::ArrowDown
                | LauncherEvent::Activate,
            ) => {
                self.phase = LauncherPhase::Hidden;
                Vec::new()
            }
            (LauncherPhase::Hidden, LauncherEvent::CatalogUpdated(apps)) => {
                self.catalog = apps;
                self.phase = LauncherPhase::Hidden;
                Vec::new()
            }

            (
                LauncherPhase::Open { .. },
                LauncherEvent::Toggle | LauncherEvent::Escape | LauncherEvent::Dismiss,
            ) => {
                self.phase = LauncherPhase::Hidden;
                vec![LauncherEffect::HideWindow]
            }
            (
                LauncherPhase::Open {
                    query,
                    selected,
                    results,
                },
                LauncherEvent::Open,
            ) => {
                self.phase = LauncherPhase::Open {
                    query,
                    selected,
                    results,
                };
                Vec::new()
            }
            (LauncherPhase::Open { .. }, LauncherEvent::QueryChanged(new_query)) => {
                let results = self.compute_results(&new_query, now_secs);
                self.phase = LauncherPhase::Open {
                    query: new_query,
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
                    selected: next_selected,
                    results,
                };
                Vec::new()
            }
            (
                LauncherPhase::Open {
                    query,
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
                    selected: next_selected,
                    results,
                };
                Vec::new()
            }
            (
                LauncherPhase::Open {
                    query,
                    selected,
                    results,
                },
                LauncherEvent::Activate,
            ) => match results.get(selected).cloned() {
                Some(ResultItem::App(app)) => {
                    self.frecency.record_launch(&app.id, now_secs);
                    self.phase = LauncherPhase::Hidden;
                    vec![
                        LauncherEffect::LaunchApp { target: app.path },
                        LauncherEffect::HideWindow,
                    ]
                }
                Some(ResultItem::Calc(calc_res)) => {
                    self.phase = LauncherPhase::Hidden;
                    vec![
                        LauncherEffect::CopyText {
                            text: calc_res.value,
                        },
                        LauncherEffect::HideWindow,
                    ]
                }
                None => {
                    self.phase = LauncherPhase::Open {
                        query,
                        selected,
                        results,
                    };
                    Vec::new()
                }
            },
            (
                LauncherPhase::Open {
                    query, selected, ..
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
                    selected: next_selected,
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
                selected,
                results,
            } => {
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

        let ranked = rank_apps(query, &self.catalog, &self.frecency, now_secs);
        for item in ranked.into_iter().take(self.max_app_results) {
            results.push(ResultItem::App(item.entry));
        }
        results
    }
}
