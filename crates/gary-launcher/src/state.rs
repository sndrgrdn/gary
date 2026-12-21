//! Explicit state machine driving the Gary launcher lifecycle and effects.

use gary_types::{InvariantViolation, ensure};

use crate::convert::ConvertContext;
use crate::frecency::FrecencyStore;
use crate::fx::FxRates;
use crate::search::{
    AppEntry, BuiltInCommand, LauncherRow, MAX_VISIBLE_ROWS, search_rows_with_context,
};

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
#[derive(Clone, Debug, PartialEq)]
pub enum LauncherEvent {
    Toggle,
    Open,
    Dismiss,
    SetApps(Vec<AppEntry>),
    SetFxRates(FxRates),
    SetUtcOffset(i32),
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
            LauncherEvent::SetQuery(new_query) => {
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
                } = &mut self.phase
                {
                    *confirming = None;
                    *results = search_rows_with_context(
                        &new_query,
                        &self.apps,
                        &self.frecency,
                        now_secs,
                        &ctx,
                    );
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
            "nope",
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
