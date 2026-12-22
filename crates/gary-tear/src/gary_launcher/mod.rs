//! Synchronous zero-wait Tear model for `gary-launcher`.

mod actions;
mod edit_ref;
mod helpers;
mod render_check;

use std::collections::BTreeMap;
use std::path::PathBuf;

use gary_launcher::{
    BuiltInCommand, FrecencyStore, FxRates, LauncherEffect, LauncherEvent, LauncherMachine,
    LauncherPhase, LauncherRow, LauncherSubView, MAX_QUERY_CHARS, MAX_VISIBLE_ROWS, QuerySelection,
};
use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{AwakeMode, Permission, Platform, PowerAction};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::ui_check::assert_true;
use actions::{AppsPreset, LauncherAction, apps_for_preset, launcher_choices};
use edit_ref::{apply_ref_edit, check_selection_invariant, expected_copy_value, truncate_chars};
use helpers::{
    RefPhase, StepSnapshot, TempDir, assert_math, confirm_on_submit, expect_eq, utc_label,
    wrap_index,
};
use render_check::{RenderCtx, check_render_matrix_once, check_rendered_frame};

const BASE_NOW_UNIX: u64 = 1_700_000_000;
const STEP_SECS: u64 = 10;
const SAMPLE_FX_JSON: &str = r#"{"base":"EUR","rates":{"USD":1.10,"GBP":0.85,"JPY":165.0}}"#;

pub struct LauncherApp {
    tempdir: TempDir,
    frecency_path: PathBuf,
    fx_path: PathBuf,
    machine: LauncherMachine,
    fake: FakePlatform,
    now_unix: u64,
    last_eval_unix: u64,
    apps_preset: AppsPreset,
    fx_loaded: bool,
    utc_offset: i32,
    phase: RefPhase,
    sub_view: LauncherSubView,
    awake: AwakeMode,
    frecency_counts: BTreeMap<String, u32>,
    last_clipboard: Option<String>,
    last_power: Option<PowerAction>,
    reloads: u64,
    quits: u64,
}

impl LauncherApp {
    fn open() -> Result<Self, Failure> {
        check_render_matrix_once()?;
        let tempdir = TempDir::new()?;
        let frecency_path = tempdir.0.join("frecency.json");
        let fx_path = tempdir.0.join("fx-rates.json");
        let frecency = FrecencyStore::load(&frecency_path);
        assert_true(
            frecency.is_empty(),
            "initial-frecency-empty",
            "missing path should load empty",
        )?;
        Ok(Self {
            tempdir,
            frecency_path,
            fx_path,
            machine: LauncherMachine::new(apps_for_preset(AppsPreset::Sample), frecency),
            fake: FakePlatform::new(),
            now_unix: BASE_NOW_UNIX,
            last_eval_unix: BASE_NOW_UNIX,
            apps_preset: AppsPreset::Sample,
            fx_loaded: false,
            utc_offset: 0,
            phase: RefPhase::Hidden,
            sub_view: LauncherSubView::Root,
            awake: AwakeMode::Off,
            frecency_counts: BTreeMap::new(),
            last_clipboard: None,
            last_power: None,
            reloads: 0,
            quits: 0,
        })
    }

    fn record_ref_count(&mut self, key: &str) {
        *self.frecency_counts.entry(key.to_owned()).or_insert(0) += 1;
    }

    fn apply_command(
        &mut self,
        cmd: BuiltInCommand,
        muts: &mut Vec<FakeMutation>,
    ) -> Result<(), Failure> {
        self.record_ref_count(cmd.frecency_key());
        match cmd {
            BuiltInCommand::LockScreen
            | BuiltInCommand::Sleep
            | BuiltInCommand::Restart
            | BuiltInCommand::ShutDown => {
                let action = match cmd {
                    BuiltInCommand::LockScreen => PowerAction::Lock,
                    BuiltInCommand::Sleep => PowerAction::Sleep,
                    BuiltInCommand::Restart => PowerAction::Restart,
                    _ => PowerAction::ShutDown,
                };
                self.fake
                    .power_action(action)
                    .map_err(|e| Failure::assert("power-action", e))?;
                self.last_power = Some(action);
                muts.push(FakeMutation::PowerAction(action));
            }
            BuiltInCommand::StayAwakeOff
            | BuiltInCommand::StayAwakeSystem
            | BuiltInCommand::StayAwakeDisplay => {
                let mode = match cmd {
                    BuiltInCommand::StayAwakeOff => AwakeMode::Off,
                    BuiltInCommand::StayAwakeSystem => AwakeMode::System,
                    _ => AwakeMode::Display,
                };
                self.fake
                    .set_stay_awake(mode)
                    .map_err(|e| Failure::assert("stay-awake", e))?;
                self.awake = mode;
                muts.push(FakeMutation::StayAwake(mode));
            }
            BuiltInCommand::ReloadGary => self.reloads += 1,
            BuiltInCommand::EmojiPicker
            | BuiltInCommand::MySchedule
            | BuiltInCommand::JoinNextMeeting
            | BuiltInCommand::CalculatorHistory
            | BuiltInCommand::Camera
            | BuiltInCommand::SwitchTheme
            | BuiltInCommand::NextWallpaper
            | BuiltInCommand::Equalizer => {}
            BuiltInCommand::QuitGary => self.quits += 1,
        }
        Ok(())
    }

    fn apply_effects(&mut self, effects: &[LauncherEffect]) -> Result<Vec<FakeMutation>, Failure> {
        let mut muts = Vec::new();
        for effect in effects {
            match effect {
                LauncherEffect::Show => {
                    self.sub_view = LauncherSubView::Root;
                    self.phase = RefPhase::Open {
                        query: String::new(),
                        selection: QuerySelection::Caret(0),
                        selected: 0,
                        confirming: None,
                    };
                }
                LauncherEffect::Hide => {
                    self.sub_view = LauncherSubView::Root;
                    self.phase = RefPhase::Hidden;
                }
                LauncherEffect::CopyClipboard(text) => {
                    assert_true(
                        self.fake.write_clipboard_text(text),
                        "clipboard-write",
                        "false",
                    )?;
                    self.last_clipboard = Some(text.clone());
                    muts.push(FakeMutation::WriteClipboard(text.clone()));
                }
                LauncherEffect::LaunchApp { path, .. } => {
                    self.fake
                        .activate_app(path)
                        .map_err(|e| Failure::assert("activate-app", e))?;
                    self.record_ref_count(path);
                    muts.push(FakeMutation::ActivateApp(path.clone()));
                }
                LauncherEffect::RevealInFinder(path) => {
                    self.fake
                        .reveal_in_finder(path)
                        .map_err(|e| Failure::assert("reveal-in-finder", e))?;
                    muts.push(FakeMutation::RevealInFinder(path.clone()));
                }
                LauncherEffect::RunCommand(cmd) => self.apply_command(*cmd, &mut muts)?,
                LauncherEffect::SaveFrecency => self
                    .machine
                    .frecency()
                    .save(&self.frecency_path)
                    .map_err(|e| Failure::assert("save-frecency", e))?,
                LauncherEffect::SavePrefs
                | LauncherEffect::SaveEmojiPrefs
                | LauncherEffect::SaveCalcHistory => {}
                LauncherEffect::PasteText(text) => {
                    let _ = self.fake.paste_text(text);
                    muts.push(FakeMutation::PasteText(text.clone()));
                }
                LauncherEffect::OpenUrl(url) => {
                    self.fake
                        .open_url(url)
                        .map_err(|e| Failure::assert("open-url", e))?;
                    muts.push(FakeMutation::OpenUrl(url.clone()));
                }
                LauncherEffect::RequestCalendarAccess => {
                    let _ = self.fake.permissions().request(Permission::Calendars);
                    muts.push(FakeMutation::RequestPermission(Permission::Calendars));
                }
            }
        }
        Ok(muts)
    }

    fn advance_ref_phase(&mut self, event: &LauncherEvent, prev: &StepSnapshot) {
        if matches!(event, LauncherEvent::Dismiss)
            && prev.open
            && prev.sub_view != LauncherSubView::Root
        {
            self.sub_view = LauncherSubView::Root;
            self.phase = RefPhase::Open {
                query: String::new(),
                selection: QuerySelection::Caret(0),
                selected: 0,
                confirming: None,
            };
            return;
        }
        let RefPhase::Open {
            query,
            selection,
            selected,
            confirming,
        } = &mut self.phase
        else {
            return;
        };
        if prev.sub_view != LauncherSubView::Root {
            if let Some(changed) = apply_ref_edit(event, query, selection)
                && changed
            {
                *selected = 0;
                *confirming = None;
            }
            return;
        }
        if let Some(changed) = apply_ref_edit(event, query, selection) {
            if changed {
                *selected = 0;
                *confirming = None;
            }
            return;
        }
        let subview_for_cmd = |cmd: BuiltInCommand| match cmd {
            BuiltInCommand::EmojiPicker => Some(LauncherSubView::Emoji),
            BuiltInCommand::MySchedule | BuiltInCommand::JoinNextMeeting => {
                Some(LauncherSubView::Schedule)
            }
            BuiltInCommand::CalculatorHistory => Some(LauncherSubView::CalcHistory),
            _ => None,
        };
        match event {
            LauncherEvent::SetQuery(q) => {
                let bounded = truncate_chars(q, MAX_QUERY_CHARS);
                query.clear();
                query.push_str(bounded);
                *selection = QuerySelection::Caret(query.len());
                *selected = 0;
                *confirming = None;
            }
            LauncherEvent::MoveSelection(delta) => {
                *selected = wrap_index(*selected, *delta, prev.results.len());
                *confirming = None;
            }
            LauncherEvent::SelectIndex(idx) if *idx < prev.results.len() => {
                if let Some(LauncherRow::Command(cmd)) = prev.results.get(*idx)
                    && let Some(sv) = subview_for_cmd(*cmd)
                {
                    self.sub_view = sv;
                    query.clear();
                    *selection = QuerySelection::Caret(0);
                    *selected = 0;
                    *confirming = None;
                } else {
                    *selected = *idx;
                    confirm_on_submit(*selected, confirming, &prev.results);
                }
            }
            LauncherEvent::Submit => {
                if let Some(LauncherRow::Command(cmd)) = prev.results.get(*selected)
                    && let Some(sv) = subview_for_cmd(*cmd)
                {
                    self.sub_view = sv;
                    query.clear();
                    *selection = QuerySelection::Caret(0);
                    *selected = 0;
                    *confirming = None;
                } else {
                    confirm_on_submit(*selected, confirming, &prev.results);
                }
            }
            LauncherEvent::SetApps(_)
            | LauncherEvent::SetFxRates(_)
            | LauncherEvent::SetUtcOffset(_) => {
                if let LauncherPhase::Open { results, .. } = self.machine.phase() {
                    let clamped = if results.is_empty() {
                        0
                    } else {
                        prev.selected.min(results.len() - 1)
                    };
                    *selected = clamped;
                    *confirming = prev
                        .confirming
                        .filter(|cmd| results.get(clamped) == Some(&LauncherRow::Command(*cmd)));
                }
            }
            _ => {}
        }
    }

    fn check_query_expectations(&self) -> Result<(), Failure> {
        let LauncherPhase::Open { query, results, .. } = self.machine.phase() else {
            return Ok(());
        };
        let math = results.first().and_then(|row| match row {
            LauncherRow::Math(m) => Some(m),
            LauncherRow::Meeting(_) | LauncherRow::App(_) | LauncherRow::Command(_) => None,
        });
        match query.as_str() {
            "" | "   \t " => {}
            "1" => assert_true(
                math.is_none(),
                "plain-digit-not-math",
                "query '1' is not math",
            )?,
            "0.1 + 0.2" => assert_math("math-add", math, "0.3", false)?,
            "15% of 240" => assert_math("math-percent", math, "36", false)?,
            "2^10" => assert_math("math-pow", math, "1024", false)?,
            "sin(30°)" => assert_math("math-sin-deg", math, "0.5", false)?,
            "20% off 50" => assert_math("math-pct-off", math, "40", false)?,
            "$30 + 20%" => assert_math("math-currency-pct", math, "$36", false)?,
            "5 ft 3 in to cm" => assert_math("unit-mixed", math, "160.02 cm", false)?,
            "60 mph * 2 h" => assert_math("unit-mul", math, "120 mi", false)?,
            "40 hours in work days" => assert_math("unit-work-days", math, "5 work days", false)?,
            "100 km to mi" => assert_math("unit-km-mi", math, "62.1371 mi", false)?,
            "0 c to f" => assert_math("unit-c-f", math, "32 °F", false)?,
            "255 to hex" => assert_math("base-hex", math, "0xFF", false)?,
            "#ff5500 to rgb" => assert_math("color-rgb", math, "rgb(255, 85, 0)", false)?,
            "1700000000 to date" => {
                assert_math("timestamp-date", math, &utc_label(self.utc_offset), true)?;
            }
            "now in tokyo" => assert_math("timezone-tokyo", math, " JST", true)?,
            "100 usd to eur" if self.fx_loaded => assert_math("fx-usd-eur", math, " EUR", true)?,
            "100 usd to eur" => assert_true(math.is_none(), "fx-usd-eur-empty", "no rates")?,
            "sa" if self.apps_preset != AppsPreset::Empty => {
                let hit = results
                    .iter()
                    .any(|r| matches!(r, LauncherRow::App(a) if a.name.starts_with("Sa")));
                assert_true(hit, "app-prefix-sa", "expected Safari for 'sa'")?;
            }
            "vsc" if self.apps_preset != AppsPreset::Empty => {
                let hit = results
                    .iter()
                    .any(|r| matches!(r, LauncherRow::App(a) if a.name == "Visual Studio Code"));
                assert_true(hit, "fuzzy-vsc", "expected Visual Studio Code for 'vsc'")?;
            }
            _ => {}
        }
        Ok(())
    }

    fn assert_frecency_counts(&self, store: &FrecencyStore, check: &str) -> Result<(), Failure> {
        expect_eq(check, &self.frecency_counts.len(), &store.len())?;
        for (key, &want) in &self.frecency_counts {
            expect_eq(check, &Some(want), &store.get(key).map(|e| e.count))?;
        }
        Ok(())
    }

    fn verify_after_step(
        &self,
        prev: &StepSnapshot,
        event: &LauncherEvent,
        effects: &[LauncherEffect],
        want_muts: &[FakeMutation],
    ) -> Result<(), Failure> {
        expect_eq(
            "fake-mutations",
            &want_muts,
            &self.fake.take_mutations().as_slice(),
        )?;
        expect_eq("stay-awake-mode", &self.awake, &self.fake.stay_awake_mode())?;
        if effects.contains(&LauncherEffect::Hide) {
            expect_eq(
                "hide-effect-first",
                &Some(&LauncherEffect::Hide),
                &effects.first(),
            )?;
        }
        for effect in effects {
            if let LauncherEffect::RunCommand(cmd) = effect
                && cmd.needs_confirm()
            {
                expect_eq("confirm-gate-bypass", &Some(*cmd), &prev.confirming)?;
            }
        }
        if let LauncherEvent::Submit = event
            && prev.open
            && prev.sub_view == LauncherSubView::Root
            && let Some(LauncherRow::Command(cmd)) = prev.results.get(prev.selected)
            && *cmd != BuiltInCommand::EmojiPicker
            && *cmd != BuiltInCommand::MySchedule
            && *cmd != BuiltInCommand::CalculatorHistory
            && cmd.needs_confirm()
            && prev.confirming != Some(*cmd)
        {
            let ran = effects
                .iter()
                .any(|e| matches!(e, LauncherEffect::RunCommand(_)));
            assert_true(!ran, "destructive-first-submit", "ran on first submit")?;
        }
        if let LauncherEvent::RevealSelected = event
            && prev.open
            && prev.sub_view == LauncherSubView::Root
        {
            let want = matches!(prev.results.get(prev.selected), Some(LauncherRow::App(_)));
            let got = effects
                .iter()
                .any(|e| matches!(e, LauncherEffect::RevealInFinder(_)));
            expect_eq("reveal-selected", &want, &got)?;
        }
        if let LauncherEvent::CopySelected = event
            && prev.open
            && prev.sub_view == LauncherSubView::Root
        {
            let want = prev.results.get(prev.selected).map(expected_copy_value);
            let got = effects.iter().find_map(|e| match e {
                LauncherEffect::CopyClipboard(val) => Some(val.clone()),
                _ => None,
            });
            expect_eq("copy-selected", &want, &got)?;
            if want.is_some() {
                expect_eq(
                    "copy-selected-readback",
                    &want,
                    &self.fake.read_clipboard_text(),
                )?;
            }
        }
        if self.machine.sub_view() == LauncherSubView::Root {
            self.check_query_expectations()?;
            check_rendered_frame(
                self.machine.phase(),
                RenderCtx {
                    now_unix: self.last_eval_unix,
                    utc_offset_secs: self.utc_offset,
                    fx_loaded: self.fx_loaded,
                    apps_preset: self.apps_preset,
                },
            )?;
        }
        self.check_state()
    }

    fn check_state(&self) -> Result<(), Failure> {
        self.machine
            .check_invariants()
            .map_err(|v| Failure::assert("launcher-invariants", v.to_string()))?;
        self.fake
            .check_invariants()
            .map_err(|v| Failure::assert("fake-invariants", v.to_string()))?;
        assert_true(
            self.tempdir.0.exists(),
            "tempdir-missing",
            "tempdir vanished",
        )?;
        expect_eq(
            "utc-offset",
            &self.utc_offset,
            &self.machine.utc_offset_secs(),
        )?;
        expect_eq("sub-view", &self.sub_view, &self.machine.sub_view())?;
        match (&self.phase, self.machine.phase()) {
            (RefPhase::Hidden, LauncherPhase::Hidden) => {}
            (
                RefPhase::Open {
                    query: wq,
                    selection: wsel,
                    selected: ws,
                    confirming: wc,
                },
                LauncherPhase::Open {
                    query,
                    selection,
                    results,
                    selected,
                    confirming,
                },
            ) => {
                check_selection_invariant(query, *selection)?;
                assert_true(results.len() <= MAX_VISIBLE_ROWS, "results-cap", "over cap")?;
                if self.sub_view == LauncherSubView::Root {
                    if query.trim().is_empty() {
                        assert_true(
                            !results.iter().any(|r| matches!(r, LauncherRow::Math(_))),
                            "blank-query-no-math",
                            "blank query must not return math",
                        )?;
                    }
                    expect_eq("query", wq, query)?;
                    expect_eq("selection", wsel, selection)?;
                    expect_eq("selected", ws, selected)?;
                    expect_eq("confirming", wc, confirming)?;
                }
            }
            (want, got) => {
                return Err(Failure::mismatch(
                    "phase",
                    format!("{want:?}"),
                    format!("{got:?}"),
                ));
            }
        }
        self.assert_frecency_counts(self.machine.frecency(), "frecency-counts")
    }

    fn apply_event(&mut self, event: LauncherEvent) -> Result<Value, Failure> {
        self.now_unix = self.now_unix.saturating_add(STEP_SECS);
        let prev_query = match self.machine.phase() {
            LauncherPhase::Open { query, .. } => Some(query.clone()),
            LauncherPhase::Hidden => None,
        };
        let prev = StepSnapshot::from_phase(self.machine.phase(), self.machine.sub_view());
        let effects = self.machine.step(event.clone(), self.now_unix);
        let reevaluated = matches!(
            event,
            LauncherEvent::SetQuery(_)
                | LauncherEvent::SetApps(_)
                | LauncherEvent::SetFxRates(_)
                | LauncherEvent::SetUtcOffset(_)
        ) || matches!(
            (&prev_query, self.machine.phase()),
            (Some(before), LauncherPhase::Open { query: after, .. }) if before != after
        );
        if reevaluated {
            self.last_eval_unix = self.now_unix;
        }
        self.advance_ref_phase(&event, &prev);
        let want_muts = self.apply_effects(&effects)?;
        self.verify_after_step(&prev, &event, &effects, &want_muts)?;
        Ok(json!({
            "phase": self.observe_phase(),
            "awake": self.awake,
            "effects": effects.len(),
            "nowUnix": self.now_unix,
        }))
    }

    fn observe_phase(&self) -> Value {
        match &self.phase {
            RefPhase::Hidden => json!({ "open": false }),
            RefPhase::Open {
                query,
                selected,
                confirming,
                ..
            } => {
                json!({ "open": true, "query": query, "selected": selected, "confirming": confirming })
            }
        }
    }

    fn apply(&mut self, action: LauncherAction) -> Result<Value, Failure> {
        match action {
            LauncherAction::Toggle => self.apply_event(LauncherEvent::Toggle),
            LauncherAction::Open => self.apply_event(LauncherEvent::Open),
            LauncherAction::Dismiss => self.apply_event(LauncherEvent::Dismiss),
            LauncherAction::SetApps { preset } => {
                self.apps_preset = preset;
                self.apply_event(LauncherEvent::SetApps(apps_for_preset(preset)))
            }
            LauncherAction::SetFxRates { loaded } => {
                let fx = if loaded {
                    FxRates::parse_frankfurter_json(SAMPLE_FX_JSON, self.now_unix)
                        .map_err(|e| Failure::assert("sample-fx", e))?
                } else {
                    FxRates::default()
                };
                fx.save(&self.fx_path)
                    .map_err(|e| Failure::assert("save-fx", e))?;
                let reloaded = FxRates::load(&self.fx_path);
                expect_eq("fx-reload-roundtrip", &fx, &reloaded)?;
                self.fx_loaded = loaded;
                self.apply_event(LauncherEvent::SetFxRates(reloaded))
            }
            LauncherAction::SetUtcOffset { offset_secs } => {
                self.utc_offset = offset_secs;
                self.apply_event(LauncherEvent::SetUtcOffset(offset_secs))
            }
            LauncherAction::TypeQuery { query } => self.apply_event(LauncherEvent::SetQuery(query)),
            LauncherAction::InsertText { text } => {
                self.apply_event(LauncherEvent::InsertText(text))
            }
            LauncherAction::Backspace => self.apply_event(LauncherEvent::Backspace),
            LauncherAction::DeleteWordBackward => {
                self.apply_event(LauncherEvent::DeleteWordBackward)
            }
            LauncherAction::SelectAll => self.apply_event(LauncherEvent::SelectAll),
            LauncherAction::MoveCaretLeft => self.apply_event(LauncherEvent::MoveCaretLeft),
            LauncherAction::MoveCaretRight => self.apply_event(LauncherEvent::MoveCaretRight),
            LauncherAction::MoveSelection { delta } => {
                self.apply_event(LauncherEvent::MoveSelection(delta))
            }
            LauncherAction::SelectIndex { index } => {
                self.apply_event(LauncherEvent::SelectIndex(index))
            }
            LauncherAction::Submit => self.apply_event(LauncherEvent::Submit),
            LauncherAction::RevealSelected => self.apply_event(LauncherEvent::RevealSelected),
            LauncherAction::CopySelected => self.apply_event(LauncherEvent::CopySelected),
            LauncherAction::ReloadFrecency => {
                self.machine
                    .frecency()
                    .save(&self.frecency_path)
                    .map_err(|e| Failure::assert("reload-save-frecency", e))?;
                let reloaded = FrecencyStore::load(&self.frecency_path);
                reloaded
                    .check_invariants()
                    .map_err(|v| Failure::assert("reloaded-frecency-invariants", v.to_string()))?;
                expect_eq("reloaded-frecency-eq", self.machine.frecency(), &reloaded)?;
                self.assert_frecency_counts(&reloaded, "reloaded-frecency-counts")?;
                Ok(json!({ "reloadedEntries": reloaded.len(), "nowUnix": self.now_unix }))
            }
        }
    }
}

struct LauncherHost;

impl Host for LauncherHost {
    type App = LauncherApp;
    type Action = LauncherAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<LauncherApp, Failure> {
        LauncherApp::open()
    }

    fn act(
        &self,
        app: &mut LauncherApp,
        action: LauncherAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &LauncherApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "phase": app.observe_phase(),
            "awake": app.awake,
            "utcOffsetSecs": app.utc_offset,
            "fxLoaded": app.fx_loaded,
            "frecencyEntries": app.frecency_counts.len(),
            "lastClipboard": app.last_clipboard,
            "lastPower": app.last_power,
            "reloads": app.reloads,
            "quits": app.quits,
            "nowUnix": app.now_unix,
        }))
    }
}

pub struct GaryLauncherTest;

impl Test for GaryLauncherTest {
    type State = ();
    type Action = LauncherAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-launcher".to_owned(),
            description: Some("gary-launcher state machine, UTF-8 editing, conversions, confirm gate, CopySelected, FakePlatform mutations, and hermetic persistence".to_owned()),
            max_steps: Some(28),
            bug: None,
            services: None,
            hosts: vec!["launcher".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("launcher", LauncherHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<LauncherAction>> {
        launcher_choices()
    }

    fn act(&self, w: &mut World<'_, ()>, action: LauncherAction) -> Result<(), Failure> {
        w.send("launcher", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        w.app::<LauncherApp>("launcher").check_state()
    }
}
