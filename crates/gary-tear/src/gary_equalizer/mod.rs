//! Deep-water Tear model for the `gary-equalizer` Gary App.

mod render_check;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use gary_equalizer::{
    EqMode, EqualizerEffect, EqualizerEvent, EqualizerMachine, EqualizerPhase, EqualizerStore,
    OutputState, PresetFilter,
};
use gary_types::{Equalizer, EqualizerBandType};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

static VISUAL_CHECKED: AtomicBool = AtomicBool::new(false);
static NEXT_DIR_ID: AtomicU64 = AtomicU64::new(1);

const OUTPUTS: [(&str, &str, &str); 5] = [
    ("BuiltInSpeakerDevice", "MacBook Pro Speakers", "builtin"),
    (
        "BuiltInHeadphoneOutputDevice",
        "External Headphones",
        "builtin",
    ),
    (
        "90-9C-4A-D5-EC-BD:output",
        "Sander’s AirPods Max",
        "bluetooth",
    ),
    (
        "AppleUSBAudioEngine:Apple Inc.:Studio Display XDR:00008150-001239363A88401C:10,11",
        "Studio Display XDR",
        "usb",
    ),
    ("hd6xx-uid", "Sennheiser HD 6XX", "usb"),
];

const PRESET_IDS: [&str; 12] = [
    "off",
    "hd6xx-harman",
    "hd6xx-optimum",
    "hd6xx-harman-plus",
    "hd6xx-worn-pads",
    "airpods-max-harman",
    "airpods-pro2-autoeq",
    "macbook-balanced",
    "studio-display-flat",
    "warm-full",
    "late-night",
    "bass-boost",
];

const VALID_APO: &str = "Preamp: -3.5 dB\n\
Filter 1: ON LSC Fc 105 Hz Gain 4.0 dB Q 0.70\n\
Filter 2: ON PK Fc 1200 Hz Gain -1.5 dB Q 2.00\n\
Filter 3: ON HSC Fc 8000 Hz Gain -1.2 dB Q 0.70\n";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum EqAction {
    ToggleOpen,
    SetTab { tab_idx: usize },
    TogglePresetFilter,
    SetOutput { idx: Option<usize> },
    SelectPreset { id: String },
    ToggleBypass,
    SetExtraBass { db: f64 },
    SetTreble { db: f64 },
    ToggleAutoPreamp,
    SetGraphicBand { index: usize, gain_db: f64 },
    ResetGraphicFlat,
    AddBand,
    SelectBand { index: usize },
    RemoveSelectedBand,
    SetBandType { index: usize, kind_idx: usize },
    SetBandFreq { index: usize, freq_hz: f64 },
    SetBandGain { index: usize, gain_db: f64 },
    SetBandQ { index: usize, q: f64 },
    ToggleBandEnabled { index: usize },
    SetPreamp { db: f64 },
    ToggleAb,
    ImportApo { valid: bool },
    SetProblem { msg: Option<String> },
    SaveAndReload,
}

pub struct EqualizerApp {
    machine: EqualizerMachine,
    expected_presets: BTreeMap<String, String>,
    current_output: Option<String>,
}

impl EqualizerApp {
    fn open() -> Result<Self, Failure> {
        if !VISUAL_CHECKED.swap(true, Ordering::Relaxed) {
            render_check::verify_all_visual_states()?;
        }
        Ok(Self {
            machine: EqualizerMachine::new(EqualizerStore::default()),
            expected_presets: BTreeMap::new(),
            current_output: None,
        })
    }

    fn verify_post_step(&self, effects: &[EqualizerEffect], op_name: &str) -> Result<(), Failure> {
        self.machine
            .check_invariants()
            .map_err(|e| Failure::assert("eq-invariant", format!("{op_name}: {e}")))?;
        if let Some(eq) = self.machine.compose_equalizer() {
            if eq.bands.len() > Equalizer::MAX_BANDS {
                return Err(Failure::assert(
                    "eq-max-bands",
                    format!(
                        "{op_name}: {} bands > {}",
                        eq.bands.len(),
                        Equalizer::MAX_BANDS
                    ),
                ));
            }
            eq.validate()
                .map_err(|e| Failure::assert("eq-invalid-spec", format!("{op_name}: {e}")))?;
        }
        for effect in effects {
            if let EqualizerEffect::ApplyAudio(Some(eq)) = effect {
                eq.validate()
                    .map_err(|e| Failure::assert("eq-effect-invalid", format!("{op_name}: {e}")))?;
            }
        }
        Ok(())
    }

    fn check_preset_filter(&self, op_name: &str) -> Result<(), Failure> {
        let EqualizerPhase::Open { preset_filter, .. } = self.machine.phase() else {
            return Ok(());
        };
        let visible: Vec<&str> = self
            .machine
            .visible_presets()
            .into_iter()
            .map(|p| p.id.as_str())
            .collect();
        let all_len = self.machine.all_presets().len();
        match preset_filter {
            PresetFilter::All => {
                if visible.len() != all_len {
                    return Err(Failure::assert(
                        "eq-filter-all-missing",
                        format!(
                            "{op_name}: PresetFilter::All showed {} of {all_len}",
                            visible.len()
                        ),
                    ));
                }
            }
            PresetFilter::Smart => {
                let active = self
                    .machine
                    .active_profile()
                    .map(|p| p.preset_id.as_str())
                    .unwrap_or("off");
                let keep_if_active = |id: &str| active == id;
                match self.current_output.as_deref() {
                    Some("BuiltInSpeakerDevice") => {
                        if !visible.contains(&"macbook-balanced") {
                            return Err(Failure::assert(
                                "eq-smart-mbp-missing",
                                format!("{op_name}: MacBook smart preset missing: {visible:?}"),
                            ));
                        }
                        for other in [
                            "hd6xx-harman",
                            "airpods-max-harman",
                            "airpods-pro2-autoeq",
                            "studio-display-flat",
                        ] {
                            if !keep_if_active(other) && visible.contains(&other) {
                                return Err(Failure::assert(
                                    "eq-smart-mbp-leak",
                                    format!(
                                        "{op_name}: unrelated preset {other} leaked on MacBook: {visible:?}"
                                    ),
                                ));
                            }
                        }
                    }
                    Some("hd6xx-uid") | Some("BuiltInHeadphoneOutputDevice") => {
                        for want in ["hd6xx-harman", "hd6xx-optimum", "hd6xx-worn-pads"] {
                            if !visible.contains(&want) {
                                return Err(Failure::assert(
                                    "eq-smart-hd6xx-missing",
                                    format!(
                                        "{op_name}: HD 6XX smart preset {want} missing: {visible:?}"
                                    ),
                                ));
                            }
                        }
                        for other in [
                            "macbook-balanced",
                            "airpods-max-harman",
                            "airpods-pro2-autoeq",
                            "studio-display-flat",
                        ] {
                            if !keep_if_active(other) && visible.contains(&other) {
                                return Err(Failure::assert(
                                    "eq-smart-hd6xx-leak",
                                    format!(
                                        "{op_name}: unrelated preset {other} leaked on HD 6XX: {visible:?}"
                                    ),
                                ));
                            }
                        }
                    }
                    Some("90-9C-4A-D5-EC-BD:output") => {
                        if !visible.contains(&"airpods-max-harman") {
                            return Err(Failure::assert(
                                "eq-smart-apmax-missing",
                                format!("{op_name}: AirPods Max smart preset missing: {visible:?}"),
                            ));
                        }
                        for other in [
                            "hd6xx-harman",
                            "macbook-balanced",
                            "airpods-pro2-autoeq",
                            "studio-display-flat",
                        ] {
                            if !keep_if_active(other) && visible.contains(&other) {
                                return Err(Failure::assert(
                                    "eq-smart-apmax-leak",
                                    format!(
                                        "{op_name}: unrelated preset {other} leaked on AirPods Max: {visible:?}"
                                    ),
                                ));
                            }
                        }
                    }
                    Some(
                        "AppleUSBAudioEngine:Apple Inc.:Studio Display XDR:00008150-001239363A88401C:10,11",
                    ) => {
                        if !visible.contains(&"studio-display-flat") {
                            return Err(Failure::assert(
                                "eq-smart-sd-missing",
                                format!(
                                    "{op_name}: Studio Display smart preset missing: {visible:?}"
                                ),
                            ));
                        }
                        for other in [
                            "hd6xx-harman",
                            "macbook-balanced",
                            "airpods-max-harman",
                            "airpods-pro2-autoeq",
                        ] {
                            if !keep_if_active(other) && visible.contains(&other) {
                                return Err(Failure::assert(
                                    "eq-smart-sd-leak",
                                    format!(
                                        "{op_name}: unrelated preset {other} leaked on Studio Display: {visible:?}"
                                    ),
                                ));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn apply(&mut self, action: EqAction) -> Result<Value, Failure> {
        let label = format!("{action:?}");
        let effects = match action {
            EqAction::ToggleOpen => self.machine.step(EqualizerEvent::ToggleOpen),
            EqAction::SetTab { tab_idx } => {
                let tab = EqMode::ALL[tab_idx % EqMode::ALL.len()];
                self.machine.step(EqualizerEvent::SetTab(tab))
            }
            EqAction::TogglePresetFilter => {
                let effs = self.machine.step(EqualizerEvent::TogglePresetFilter);
                self.check_preset_filter(&label)?;
                effs
            }
            EqAction::SetOutput { idx } => {
                let next = match idx {
                    Some(i) => {
                        let (id, name, transport) = OUTPUTS[i % OUTPUTS.len()];
                        self.current_output = Some(id.to_owned());
                        OutputState::Connected {
                            id: id.to_owned(),
                            name: name.to_owned(),
                            transport: transport.to_owned(),
                        }
                    }
                    None => {
                        self.current_output = None;
                        OutputState::Disconnected
                    }
                };
                let effs = self.machine.step(EqualizerEvent::SetOutput(next));
                if let Some(ref oid) = self.current_output
                    && let Some(expected_preset) = self.expected_presets.get(oid)
                    && let Some(profile) = self.machine.active_profile()
                    && profile.mode == EqMode::Preset
                    && &profile.preset_id != expected_preset
                {
                    return Err(Failure::assert(
                        "eq-per-device-mismatch",
                        format!(
                            "device {oid} expected preset {expected_preset}, got {}",
                            profile.preset_id
                        ),
                    ));
                }
                if self.current_output.is_none() && self.machine.compose_equalizer().is_some() {
                    return Err(Failure::assert(
                        "eq-disconnected-active",
                        "disconnected output must produce None equalizer",
                    ));
                }
                self.check_preset_filter(&label)?;
                effs
            }
            EqAction::SelectPreset { id } => {
                if let Some(ref oid) = self.current_output {
                    self.expected_presets.insert(oid.clone(), id.clone());
                }
                self.machine.step(EqualizerEvent::SelectPreset(id))
            }
            EqAction::ToggleBypass => {
                let effs = self.machine.step(EqualizerEvent::ToggleBypass);
                if self.machine.active_profile().is_some_and(|p| p.bypass)
                    && self.machine.compose_equalizer().is_some()
                {
                    return Err(Failure::assert(
                        "eq-bypass-leaked",
                        "bypassed equalizer must compose to None",
                    ));
                }
                effs
            }
            EqAction::SetExtraBass { db } => self.machine.step(EqualizerEvent::SetExtraBass(db)),
            EqAction::SetTreble { db } => self.machine.step(EqualizerEvent::SetTreble(db)),
            EqAction::ToggleAutoPreamp => self.machine.step(EqualizerEvent::ToggleAutoPreamp),
            EqAction::SetGraphicBand { index, gain_db } => self
                .machine
                .step(EqualizerEvent::SetGraphicBand { index, gain_db }),
            EqAction::ResetGraphicFlat => self.machine.step(EqualizerEvent::ResetGraphicFlat),
            EqAction::AddBand => self.machine.step(EqualizerEvent::AddBand),
            EqAction::SelectBand { index } => self.machine.step(EqualizerEvent::SelectBand(index)),
            EqAction::RemoveSelectedBand => self.machine.step(EqualizerEvent::RemoveSelectedBand),
            EqAction::SetBandType { index, kind_idx } => {
                let kind = EqualizerBandType::ALL[kind_idx % EqualizerBandType::ALL.len()];
                self.machine
                    .step(EqualizerEvent::SetBandType { index, kind })
            }
            EqAction::SetBandFreq { index, freq_hz } => self
                .machine
                .step(EqualizerEvent::SetBandFreq { index, freq_hz }),
            EqAction::SetBandGain { index, gain_db } => self
                .machine
                .step(EqualizerEvent::SetBandGain { index, gain_db }),
            EqAction::SetBandQ { index, q } => {
                self.machine.step(EqualizerEvent::SetBandQ { index, q })
            }
            EqAction::ToggleBandEnabled { index } => {
                self.machine.step(EqualizerEvent::ToggleBandEnabled(index))
            }
            EqAction::SetPreamp { db } => self.machine.step(EqualizerEvent::SetPreamp(db)),
            EqAction::ToggleAb => {
                let effs = self.machine.step(EqualizerEvent::ToggleAb);
                if let Some(ref oid) = self.current_output
                    && let Some(profile) = self.machine.active_profile()
                    && profile.mode == EqMode::Preset
                {
                    self.expected_presets
                        .insert(oid.clone(), profile.preset_id.clone());
                }
                effs
            }
            EqAction::ImportApo { valid } => {
                let before = self.machine.store().custom_presets.len();
                let raw = if valid {
                    VALID_APO.to_owned()
                } else {
                    "not an autoeq file".to_owned()
                };
                let effs = self.machine.step(EqualizerEvent::ImportApoText(raw));
                let after = self.machine.store().custom_presets.len();
                if valid && after != before + 1 {
                    return Err(Failure::assert(
                        "eq-apo-import-missing",
                        format!("expected custom preset count {before} -> +1, got {after}"),
                    ));
                }
                if !valid && after != before {
                    return Err(Failure::assert(
                        "eq-apo-invalid-imported",
                        "malformed AutoEQ text must not create a custom preset",
                    ));
                }
                if valid
                    && let Some(ref oid) = self.current_output
                    && let Some(last) = self.machine.store().custom_presets.last()
                {
                    self.expected_presets.insert(oid.clone(), last.id.clone());
                }
                effs
            }
            EqAction::SetProblem { msg } => self.machine.step(EqualizerEvent::SetProblem(msg)),
            EqAction::SaveAndReload => {
                let id = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
                let dir =
                    std::env::temp_dir().join(format!("gary-tear-eq-{}-{id}", std::process::id()));
                let path = dir.join("equalizer.json");
                self.machine
                    .store()
                    .save(&path)
                    .map_err(|e| Failure::assert("eq-save", e))?;
                let loaded = EqualizerStore::load(&path);
                drop(std::fs::remove_dir_all(&dir));
                if loaded.devices.len() != self.machine.store().devices.len()
                    || loaded.custom_presets.len() != self.machine.store().custom_presets.len()
                {
                    return Err(Failure::assert(
                        "eq-store-roundtrip",
                        "reloaded EqualizerStore does not match saved store",
                    ));
                }
                Vec::new()
            }
        };

        self.verify_post_step(&effects, &label)?;
        Ok(json!({
            "open": self.machine.is_open(),
            "preset": self.machine.summary().preset_id,
            "active": self.machine.compose_equalizer().is_some(),
        }))
    }
}

struct EqualizerHost;

impl Host for EqualizerHost {
    type App = EqualizerApp;
    type Action = EqAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<EqualizerApp, Failure> {
        EqualizerApp::open()
    }

    fn act(
        &self,
        app: &mut EqualizerApp,
        action: EqAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &EqualizerApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "open": app.machine.is_open(),
            "output": app.current_output,
            "summary": app.machine.summary(),
        }))
    }
}

pub struct GaryEqualizerTest;

impl Test for GaryEqualizerTest {
    type State = ();
    type Action = EqAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-equalizer".to_owned(),
            description: Some(
                "gary-equalizer: per-output presets, 10-band graphic, parametric editing, AutoEQ import, and Dark/Light Rune GPU checks"
                    .to_owned(),
            ),
            max_steps: Some(20),
            bug: None,
            services: None,
            hosts: vec!["equalizer".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("equalizer", EqualizerHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<EqAction>> {
        let mut out = vec![
            Choice::exact(EqAction::ToggleOpen).weight(2),
            Choice::exact(EqAction::SetTab { tab_idx: 0 }),
            Choice::exact(EqAction::SetTab { tab_idx: 1 }),
            Choice::exact(EqAction::SetTab { tab_idx: 2 }),
            Choice::exact(EqAction::TogglePresetFilter).weight(2),
            Choice::exact(EqAction::SetOutput { idx: None }),
            Choice::exact(EqAction::SetOutput { idx: Some(0) }).weight(2),
            Choice::exact(EqAction::SetOutput { idx: Some(1) }).weight(2),
            Choice::exact(EqAction::SetOutput { idx: Some(2) }),
            Choice::exact(EqAction::SetOutput { idx: Some(3) }),
            Choice::exact(EqAction::SetOutput { idx: Some(4) }),
            Choice::exact(EqAction::ToggleBypass),
            Choice::exact(EqAction::SetExtraBass { db: 0.0 }),
            Choice::exact(EqAction::SetExtraBass { db: 3.5 }),
            Choice::exact(EqAction::SetExtraBass { db: 12.0 }),
            Choice::exact(EqAction::SetTreble { db: -2.0 }),
            Choice::exact(EqAction::SetTreble { db: 2.5 }),
            Choice::exact(EqAction::ToggleAutoPreamp),
            Choice::exact(EqAction::SetGraphicBand {
                index: 1,
                gain_db: 4.5,
            }),
            Choice::exact(EqAction::SetGraphicBand {
                index: 7,
                gain_db: -3.0,
            }),
            Choice::exact(EqAction::ResetGraphicFlat),
            Choice::exact(EqAction::AddBand),
            Choice::exact(EqAction::SelectBand { index: 0 }),
            Choice::exact(EqAction::RemoveSelectedBand),
            Choice::exact(EqAction::SetBandType {
                index: 0,
                kind_idx: 1,
            }),
            Choice::exact(EqAction::SetBandFreq {
                index: 0,
                freq_hz: 220.0,
            }),
            Choice::exact(EqAction::SetBandGain {
                index: 0,
                gain_db: 3.0,
            }),
            Choice::exact(EqAction::SetBandQ { index: 0, q: 1.8 }),
            Choice::exact(EqAction::ToggleBandEnabled { index: 0 }),
            Choice::exact(EqAction::SetPreamp { db: -4.0 }),
            Choice::exact(EqAction::ToggleAb),
            Choice::exact(EqAction::ImportApo { valid: true }),
            Choice::exact(EqAction::ImportApo { valid: false }),
            Choice::exact(EqAction::SetProblem {
                msg: Some("System Audio Recording permission denied".to_owned()),
            }),
            Choice::exact(EqAction::SetProblem { msg: None }),
            Choice::exact(EqAction::SaveAndReload),
        ];
        for id in PRESET_IDS {
            out.push(Choice::exact(EqAction::SelectPreset { id: id.to_owned() }));
        }
        out
    }

    fn act(&self, w: &mut World<'_, ()>, action: EqAction) -> Result<(), Failure> {
        w.send("equalizer", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<EqualizerApp>("equalizer");
        app.machine
            .check_invariants()
            .map_err(|e| Failure::assert("eq-invariant", e.to_string()))
    }
}
