//! Root-view submission, clipboard, favorites, hiding, and invariant checking for [`LauncherMachine`].

use gary_types::{InvariantViolation, ensure};

use super::{
    LauncherEffect, LauncherMachine, LauncherPhase, LauncherSubView, MAX_QUERY_CHARS,
    QuerySelection, meeting_open_url,
};
use crate::search::{BuiltInCommand, LauncherRow, MAX_VISIBLE_ROWS, next_meeting};

impl LauncherMachine {
    pub(super) fn copy_selected_root(&mut self) -> Vec<LauncherEffect> {
        let copied = match &self.phase {
            LauncherPhase::Hidden => None,
            LauncherPhase::Open {
                results, selected, ..
            } => match results.get(*selected) {
                Some(LauncherRow::Math(math)) => Some(math.copy_value.clone()),
                Some(LauncherRow::Meeting(ev)) => {
                    Some(ev.meeting_url.clone().unwrap_or_else(|| ev.title.clone()))
                }
                Some(LauncherRow::App(app)) => Some(app.path.clone()),
                Some(LauncherRow::Command(cmd)) => Some(cmd.title().to_owned()),
                None => None,
            },
        };
        if let Some(value) = copied {
            self.hide_reset();
            vec![LauncherEffect::Hide, LauncherEffect::CopyClipboard(value)]
        } else {
            Vec::new()
        }
    }

    pub(super) fn copy_full_math(&mut self) -> Vec<LauncherEffect> {
        let value = match &self.phase {
            LauncherPhase::Open {
                query,
                results,
                selected,
                ..
            } => match results.get(*selected) {
                Some(LauncherRow::Math(math)) => {
                    Some(format!("{} = {}", query.trim(), math.display))
                }
                _ => None,
            },
            LauncherPhase::Hidden => None,
        };
        if let Some(v) = value {
            self.hide_reset();
            vec![LauncherEffect::Hide, LauncherEffect::CopyClipboard(v)]
        } else {
            Vec::new()
        }
    }

    pub(super) fn paste_selected_root(&mut self, now_secs: u64) -> Vec<LauncherEffect> {
        let LauncherPhase::Open {
            query,
            results,
            selected,
            ..
        } = &self.phase
        else {
            return Vec::new();
        };
        let Some(LauncherRow::Math(math)) = results.get(*selected).cloned() else {
            return Vec::new();
        };
        let q = query.trim().to_owned();
        self.calc_history
            .record(&q, &math.display, &math.copy_value, now_secs);
        self.hide_reset();
        vec![
            LauncherEffect::Hide,
            LauncherEffect::SaveCalcHistory,
            LauncherEffect::PasteText(math.copy_value),
        ]
    }

    pub(super) fn toggle_favorite_selected(&mut self, now_secs: u64) -> Vec<LauncherEffect> {
        if self.sub_view != LauncherSubView::Root {
            return Vec::new();
        }
        let key = match &self.phase {
            LauncherPhase::Open {
                results, selected, ..
            } => results
                .get(*selected)
                .and_then(LauncherRow::item_key)
                .map(ToOwned::to_owned),
            LauncherPhase::Hidden => None,
        };
        let Some(key) = key else {
            return Vec::new();
        };
        let _ = self.prefs.toggle_favorite(&key);
        self.refresh_open_results(now_secs);
        vec![LauncherEffect::SavePrefs]
    }

    pub(super) fn submit_open(&mut self, now_secs: u64) -> Vec<LauncherEffect> {
        match self.sub_view {
            LauncherSubView::Emoji => return self.submit_emoji(true),
            LauncherSubView::Schedule => return self.submit_schedule(false, now_secs),
            LauncherSubView::CalcHistory => return self.submit_calc_history(false),
            LauncherSubView::Root => {}
        }
        let (query_text, row, confirming) = match &self.phase {
            LauncherPhase::Hidden => return Vec::new(),
            LauncherPhase::Open {
                query,
                results,
                selected,
                confirming,
                ..
            } => {
                let Some(row) = results.get(*selected).cloned() else {
                    return Vec::new();
                };
                (query.trim().to_owned(), row, *confirming)
            }
        };

        match row {
            LauncherRow::Math(math) => {
                self.calc_history
                    .record(&query_text, &math.display, &math.copy_value, now_secs);
                self.hide_reset();
                vec![
                    LauncherEffect::Hide,
                    LauncherEffect::SaveCalcHistory,
                    LauncherEffect::CopyClipboard(math.copy_value),
                ]
            }
            LauncherRow::Meeting(ev) => {
                let url = meeting_open_url(&ev);
                self.hide_reset();
                vec![LauncherEffect::Hide, LauncherEffect::OpenUrl(url)]
            }
            LauncherRow::App(app) => {
                self.frecency.record(&app.path, now_secs);
                let mut effects = vec![LauncherEffect::Hide, LauncherEffect::SaveFrecency];
                if !query_text.is_empty() {
                    self.prefs.learn_term(&query_text, &app.path, now_secs);
                    effects.push(LauncherEffect::SavePrefs);
                }
                self.hide_reset();
                effects.push(LauncherEffect::LaunchApp {
                    path: app.path,
                    name: app.name,
                });
                effects
            }
            LauncherRow::Command(cmd) => {
                if cmd == BuiltInCommand::EmojiPicker {
                    return self.open_subview(LauncherSubView::Emoji, false);
                }
                if cmd == BuiltInCommand::MySchedule {
                    return self.open_subview(LauncherSubView::Schedule, false);
                }
                if cmd == BuiltInCommand::CalculatorHistory {
                    return self.open_subview(LauncherSubView::CalcHistory, false);
                }
                if cmd == BuiltInCommand::JoinNextMeeting {
                    if let Some(ev) = next_meeting(&self.calendar, now_secs).cloned() {
                        self.hide_reset();
                        return vec![
                            LauncherEffect::Hide,
                            LauncherEffect::OpenUrl(meeting_open_url(&ev)),
                        ];
                    }
                    return self.open_subview(LauncherSubView::Schedule, false);
                }
                if cmd.needs_confirm() && confirming != Some(cmd) {
                    if let LauncherPhase::Open {
                        confirming: slot, ..
                    } = &mut self.phase
                    {
                        *slot = Some(cmd);
                    }
                    Vec::new()
                } else {
                    let key = cmd.frecency_key();
                    self.frecency.record(key, now_secs);
                    let mut effects = vec![LauncherEffect::Hide, LauncherEffect::SaveFrecency];
                    if !query_text.is_empty() {
                        self.prefs.learn_term(&query_text, key, now_secs);
                        effects.push(LauncherEffect::SavePrefs);
                    }
                    self.hide_reset();
                    effects.push(LauncherEffect::RunCommand(cmd));
                    effects
                }
            }
        }
    }

    /// Verifies phase bounds, UTF-8 selection boundaries, store caps, and confirmation invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.frecency.check_invariants()?;
        self.prefs.check_invariants()?;
        self.emoji_prefs.check_invariants()?;
        self.calc_history.check_invariants()?;
        match &self.phase {
            LauncherPhase::Hidden => ensure(
                self.sub_view == LauncherSubView::Root && !self.sub_view_direct,
                "LauncherMachine",
                || "sub_view must reset to Root when hidden".to_owned(),
            ),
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
                if self.sub_view == LauncherSubView::Root {
                    ensure(results.len() <= MAX_VISIBLE_ROWS, "LauncherMachine", || {
                        format!(
                            "results length {} exceeds {MAX_VISIBLE_ROWS}",
                            results.len()
                        )
                    })?;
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
                }
                Ok(())
            }
        }
    }
}
