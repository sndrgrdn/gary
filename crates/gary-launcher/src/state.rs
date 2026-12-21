//! Explicit state machine driving the Gary launcher lifecycle and effects.

use gary_types::{InvariantViolation, ensure};

use crate::frecency::FrecencyStore;
use crate::search::{AppEntry, BuiltInCommand, LauncherRow, MAX_VISIBLE_ROWS, search_rows};

/// Visible phase of [`LauncherMachine`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherPhase {
    Hidden,
    Open {
        query: String,
        results: Vec<LauncherRow>,
        selected: usize,
        confirming: Option<BuiltInCommand>,
    },
}

/// Inputs handled by [`LauncherMachine::step`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherEvent {
    Toggle,
    Open,
    Dismiss,
    SetApps(Vec<AppEntry>),
    SetQuery(String),
    MoveSelection(i32),
    SelectIndex(usize),
    Submit,
    RevealSelected,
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
}

impl LauncherMachine {
    /// Creates a new hidden launcher machine with the given initial app index and frecency store.
    #[must_use]
    pub fn new(apps: Vec<AppEntry>, frecency: FrecencyStore) -> Self {
        Self {
            phase: LauncherPhase::Hidden,
            apps,
            frecency,
        }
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
                if let LauncherPhase::Open {
                    query,
                    results,
                    selected,
                    confirming,
                } = &mut self.phase
                {
                    *results = search_rows(query, &self.apps, &self.frecency, now_secs);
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
                Vec::new()
            }
            LauncherEvent::SetQuery(new_query) => {
                if let LauncherPhase::Open {
                    query,
                    results,
                    selected,
                    confirming,
                } = &mut self.phase
                {
                    *confirming = None;
                    *results = search_rows(&new_query, &self.apps, &self.frecency, now_secs);
                    *query = new_query;
                    *selected = 0;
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

    /// Verifies phase bounds, selection indices, empty-query clearing, and confirmation invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.frecency.check_invariants()?;
        match &self.phase {
            LauncherPhase::Hidden => Ok(()),
            LauncherPhase::Open {
                query,
                results,
                selected,
                confirming,
            } => {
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

fn fresh_open() -> LauncherPhase {
    LauncherPhase::Open {
        query: String::new(),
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

    use super::{LauncherEffect, LauncherEvent, LauncherMachine, LauncherPhase};
    use crate::frecency::FrecencyStore;
    use crate::search::{AppEntry, BuiltInCommand, LauncherRow};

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
            "", "  ", "sa", "restart", "quit", "shut", "lock", "2+2", "nope",
        ];
        gens::one_of(vec![
            gens::constant(LauncherEvent::Toggle),
            gens::constant(LauncherEvent::Open),
            gens::constant(LauncherEvent::Dismiss),
            gens::constant_from(queries).map(|q| LauncherEvent::SetQuery(q.to_owned())),
            gens::i32_range(-10..=10).map(LauncherEvent::MoveSelection),
            gens::usize_range(0..=10).map(LauncherEvent::SelectIndex),
            gens::constant(LauncherEvent::Submit),
            gens::constant(LauncherEvent::RevealSelected),
            gens::bool().map(|empty| {
                LauncherEvent::SetApps(if empty { Vec::new() } else { sample_apps() })
            }),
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
                    LauncherPhase::Open { query, results, selected: 0, confirming: None }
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
}
