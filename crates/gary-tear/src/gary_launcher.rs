//! Synchronous zero-wait Tear model for `gary-launcher`.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_launcher::{
    AppEntry, BuiltInCommand, FrecencyStore, FxRates, LauncherEffect, LauncherEvent,
    LauncherMachine, LauncherPhase, LauncherRow, MAX_VISIBLE_ROWS, MathResult,
};
use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{AwakeMode, Platform, PowerAction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

const BASE_NOW_UNIX: u64 = 1_700_000_000;
const STEP_SECS: u64 = 10;
const SAMPLE_FX_JSON: &str = r#"{"base":"EUR","rates":{"USD":1.10,"GBP":0.85,"JPY":165.0}}"#;

const ALL_APPS: [(&str, &str); 12] = [
    ("Safari", "/Applications/Safari.app"),
    ("Slack", "/Applications/Slack.app"),
    ("Visual Studio Code", "/Applications/Visual Studio Code.app"),
    ("Mail", "/Applications/Mail.app"),
    ("Calendar", "/System/Applications/Calendar.app"),
    ("Calculator", "/System/Applications/Calculator.app"),
    ("Contacts", "/System/Applications/Contacts.app"),
    (
        "System Settings",
        "/System/Applications/System Settings.app",
    ),
    (
        "System Information",
        "/System/Applications/Utilities/System Information.app",
    ),
    ("Sublime Text", "/Applications/Sublime Text.app"),
    ("Spotify", "/Applications/Spotify.app"),
    ("Signal", "/Applications/Signal.app"),
];

const QUERIES: [&str; 24] = [
    "",
    "   \t ",
    "sa",
    "vsc",
    "1",
    "0.1 + 0.2",
    "15% of 240",
    "2^10",
    "100 km to mi",
    "0 c to f",
    "255 to hex",
    "#ff5500 to rgb",
    "1700000000 to date",
    "now in tokyo",
    "100 usd to eur",
    "restart",
    "shut down",
    "quit gary",
    "lock screen",
    "sleep",
    "stay awake: system",
    "stay awake: display",
    "stay awake: off",
    "reload gary",
];

static NEXT_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self, Failure> {
        let seq = NEXT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("gary-tear-launcher-{}-{seq}", std::process::id()));
        drop(fs::remove_dir_all(&dir));
        fs::create_dir_all(&dir).map_err(|e| Failure::assert("tempdir-create", e.to_string()))?;
        Ok(Self(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppsPreset {
    Empty,
    Sample,
    Many,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum LauncherAction {
    Toggle,
    Open,
    Dismiss,
    SetApps { preset: AppsPreset },
    SetFxRates { loaded: bool },
    SetUtcOffset { offset_secs: i32 },
    TypeQuery { query: String },
    MoveSelection { delta: i32 },
    SelectIndex { index: usize },
    Submit,
    RevealSelected,
    ReloadFrecency,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RefPhase {
    Hidden,
    Open {
        query: String,
        selected: usize,
        confirming: Option<BuiltInCommand>,
    },
}

struct StepSnapshot {
    open: bool,
    selected: usize,
    confirming: Option<BuiltInCommand>,
    results: Vec<LauncherRow>,
}

impl StepSnapshot {
    fn from_phase(phase: &LauncherPhase) -> Self {
        match phase {
            LauncherPhase::Hidden => Self {
                open: false,
                selected: 0,
                confirming: None,
                results: Vec::new(),
            },
            LauncherPhase::Open {
                selected,
                confirming,
                results,
                ..
            } => Self {
                open: true,
                selected: *selected,
                confirming: *confirming,
                results: results.clone(),
            },
        }
    }
}

fn apps_for_preset(preset: AppsPreset) -> Vec<AppEntry> {
    let slice = match preset {
        AppsPreset::Empty => &ALL_APPS[..0],
        AppsPreset::Sample => &ALL_APPS[..4],
        AppsPreset::Many => &ALL_APPS[..],
    };
    slice
        .iter()
        .map(|&(name, path)| AppEntry {
            name: name.to_owned(),
            path: path.to_owned(),
            bundle_id: None,
        })
        .collect()
}

fn wrap_index(selected: usize, delta: i32, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let len_i64 = i64::try_from(len).unwrap_or(1);
    let sel_i64 = i64::try_from(selected).unwrap_or(0);
    usize::try_from((sel_i64 + i64::from(delta)).rem_euclid(len_i64)).unwrap_or(0)
}

fn utc_label(offset_secs: i32) -> String {
    if offset_secs == 0 {
        return "UTC".to_owned();
    }
    let sign = if offset_secs >= 0 { '+' } else { '-' };
    let mins = offset_secs.unsigned_abs() / 60;
    format!("UTC{sign}{:02}:{:02}", mins / 60, mins % 60)
}

fn expect_eq<T: PartialEq + Debug>(check: &str, want: &T, got: &T) -> Result<(), Failure> {
    if want == got {
        Ok(())
    } else {
        Err(Failure::mismatch(
            check,
            format!("{want:?}"),
            format!("{got:?}"),
        ))
    }
}

fn assert_true(cond: bool, check: &str, msg: &str) -> Result<(), Failure> {
    if cond {
        Ok(())
    } else {
        Err(Failure::assert(check, msg))
    }
}

fn assert_math(
    check: &str,
    actual: Option<&MathResult>,
    want: &str,
    suffix: bool,
) -> Result<(), Failure> {
    let ok = actual.is_some_and(|r| {
        if suffix {
            r.display.ends_with(want)
        } else {
            r.display == want
        }
    });
    if ok {
        Ok(())
    } else {
        Err(Failure::mismatch(check, want, format!("{actual:?}")))
    }
}

fn confirm_on_submit(
    selected: usize,
    confirming: &mut Option<BuiltInCommand>,
    results: &[LauncherRow],
) {
    if let Some(LauncherRow::Command(cmd)) = results.get(selected)
        && cmd.needs_confirm()
        && *confirming != Some(*cmd)
    {
        *confirming = Some(*cmd);
    }
}

pub struct LauncherApp {
    tempdir: TempDir,
    frecency_path: PathBuf,
    fx_path: PathBuf,
    machine: LauncherMachine,
    fake: FakePlatform,
    now_unix: u64,
    apps_preset: AppsPreset,
    fx_loaded: bool,
    utc_offset: i32,
    phase: RefPhase,
    awake: AwakeMode,
    frecency_counts: BTreeMap<String, u32>,
    last_clipboard: Option<String>,
    last_power: Option<PowerAction>,
    reloads: u64,
    quits: u64,
}

impl LauncherApp {
    fn open() -> Result<Self, Failure> {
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
            apps_preset: AppsPreset::Sample,
            fx_loaded: false,
            utc_offset: 0,
            phase: RefPhase::Hidden,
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
            BuiltInCommand::QuitGary => self.quits += 1,
        }
        Ok(())
    }

    fn apply_effects(&mut self, effects: &[LauncherEffect]) -> Result<Vec<FakeMutation>, Failure> {
        let mut muts = Vec::new();
        for effect in effects {
            match effect {
                LauncherEffect::Show => {
                    self.phase = RefPhase::Open {
                        query: String::new(),
                        selected: 0,
                        confirming: None,
                    };
                }
                LauncherEffect::Hide => self.phase = RefPhase::Hidden,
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
            }
        }
        Ok(muts)
    }

    fn advance_ref_phase(&mut self, event: &LauncherEvent, prev: &StepSnapshot) {
        let RefPhase::Open {
            query,
            selected,
            confirming,
        } = &mut self.phase
        else {
            return;
        };
        match event {
            LauncherEvent::SetQuery(q) => {
                query.clone_from(q);
                *selected = 0;
                *confirming = None;
            }
            LauncherEvent::MoveSelection(delta) => {
                *selected = wrap_index(*selected, *delta, prev.results.len());
                *confirming = None;
            }
            LauncherEvent::SelectIndex(idx) if *idx < prev.results.len() => {
                *selected = *idx;
                confirm_on_submit(*selected, confirming, &prev.results);
            }
            LauncherEvent::Submit => confirm_on_submit(*selected, confirming, &prev.results),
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
            LauncherRow::App(_) | LauncherRow::Command(_) => None,
        });
        match query.as_str() {
            "" | "   \t " => assert_true(results.is_empty(), "blank-query-results", "non-empty")?,
            "1" => assert_true(
                math.is_none(),
                "plain-digit-not-math",
                "query '1' is not math",
            )?,
            "0.1 + 0.2" => assert_math("math-add", math, "0.3", false)?,
            "15% of 240" => assert_math("math-percent", math, "36", false)?,
            "2^10" => assert_math("math-pow", math, "1024", false)?,
            "100 km to mi" => assert_math("unit-km-mi", math, " mi", true)?,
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
        for effect in effects {
            if let LauncherEffect::RunCommand(cmd) = effect
                && cmd.needs_confirm()
            {
                expect_eq("confirm-gate-bypass", &Some(*cmd), &prev.confirming)?;
            }
        }
        if let LauncherEvent::Submit = event
            && prev.open
            && let Some(LauncherRow::Command(cmd)) = prev.results.get(prev.selected)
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
        {
            let want = matches!(prev.results.get(prev.selected), Some(LauncherRow::App(_)));
            let got = effects
                .iter()
                .any(|e| matches!(e, LauncherEffect::RevealInFinder(_)));
            expect_eq("reveal-selected", &want, &got)?;
        }
        self.check_query_expectations()?;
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
        match (&self.phase, self.machine.phase()) {
            (RefPhase::Hidden, LauncherPhase::Hidden) => {}
            (
                RefPhase::Open {
                    query: wq,
                    selected: ws,
                    confirming: wc,
                },
                LauncherPhase::Open {
                    query,
                    results,
                    selected,
                    confirming,
                },
            ) => {
                assert_true(results.len() <= MAX_VISIBLE_ROWS, "results-cap", "over cap")?;
                assert_true(
                    !query.trim().is_empty() || results.is_empty(),
                    "blank-query",
                    "non-empty",
                )?;
                expect_eq("query", wq, query)?;
                expect_eq("selected", ws, selected)?;
                expect_eq("confirming", wc, confirming)?;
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
        let prev = StepSnapshot::from_phase(self.machine.phase());
        let effects = self.machine.step(event.clone(), self.now_unix);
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
            LauncherAction::MoveSelection { delta } => {
                self.apply_event(LauncherEvent::MoveSelection(delta))
            }
            LauncherAction::SelectIndex { index } => {
                self.apply_event(LauncherEvent::SelectIndex(index))
            }
            LauncherAction::Submit => self.apply_event(LauncherEvent::Submit),
            LauncherAction::RevealSelected => self.apply_event(LauncherEvent::RevealSelected),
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
            description: Some("gary-launcher state machine, conversions, confirm gate, FakePlatform mutations, and hermetic persistence".to_owned()),
            max_steps: Some(24),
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
        let mut out = vec![
            Choice::exact(LauncherAction::Open).weight(4),
            Choice::exact(LauncherAction::Toggle).weight(3),
            Choice::exact(LauncherAction::Dismiss).weight(2),
            Choice::exact(LauncherAction::Submit).weight(5),
            Choice::exact(LauncherAction::RevealSelected).weight(2),
            Choice::exact(LauncherAction::ReloadFrecency).weight(2),
            Choice::exact(LauncherAction::SetApps {
                preset: AppsPreset::Empty,
            }),
            Choice::exact(LauncherAction::SetApps {
                preset: AppsPreset::Sample,
            }),
            Choice::exact(LauncherAction::SetApps {
                preset: AppsPreset::Many,
            })
            .weight(2),
            Choice::exact(LauncherAction::SetFxRates { loaded: false }),
            Choice::exact(LauncherAction::SetFxRates { loaded: true }).weight(2),
        ];
        out.extend(
            [0, 3_600, -18_000, 32_400]
                .into_iter()
                .map(|o| Choice::exact(LauncherAction::SetUtcOffset { offset_secs: o })),
        );
        out.extend(
            [
                (-1, 2),
                (1, 2),
                (-100, 1),
                (100, 1),
                (i32::MIN, 1),
                (i32::MAX, 1),
            ]
            .into_iter()
            .map(|(d, w)| Choice::exact(LauncherAction::MoveSelection { delta: d }).weight(w)),
        );
        out.extend(
            [0, 1, 7, 9]
                .into_iter()
                .map(|i| Choice::exact(LauncherAction::SelectIndex { index: i })),
        );
        out.extend(QUERIES.into_iter().map(|q| {
            Choice::exact(LauncherAction::TypeQuery {
                query: q.to_owned(),
            })
            .weight(2)
        }));
        out
    }

    fn act(&self, w: &mut World<'_, ()>, action: LauncherAction) -> Result<(), Failure> {
        w.send("launcher", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        w.app::<LauncherApp>("launcher").check_state()
    }
}
