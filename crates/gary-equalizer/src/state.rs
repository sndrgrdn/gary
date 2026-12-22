//! Pure deterministic state machine for the Equalizer Gary App.

use gary_types::{AudioOutputKind, Equalizer, EqualizerBand, EqualizerBandType, EqualizerSummary};

use crate::presets::{
    EqPreset, PresetCategory, built_in_presets, parse_apo_text, preset_matches_output,
};
use crate::storage::{DeviceEqProfile, EqMode, EqualizerStore, clamp_finite, clamp_step};

/// Filter controlling whether the Presets tab hides presets meant for other outputs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PresetFilter {
    #[default]
    Smart,
    All,
}

/// Active A/B comparison slot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AbSlot {
    #[default]
    A,
    B,
}

/// Short transient status message displayed inside the Equalizer window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedbackBanner {
    Info(String),
    Error(String),
}

/// Top-level window visibility and editing focus phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EqualizerPhase {
    Hidden,
    Open {
        tab: EqMode,
        preset_filter: PresetFilter,
        selected_band: Option<usize>,
        ab_slot: AbSlot,
        feedback: Option<FeedbackBanner>,
    },
}

/// Currently attached system audio output device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputState {
    Disconnected,
    Connected {
        id: String,
        name: String,
        transport: String,
    },
}

/// Input events accepted by [`EqualizerMachine::step`].
#[derive(Debug, Clone, PartialEq)]
pub enum EqualizerEvent {
    ToggleOpen,
    Open,
    Close,
    SetTab(EqMode),
    TogglePresetFilter,
    SetOutput(OutputState),
    SelectPreset(String),
    ToggleBypass,
    SetExtraBass(f64),
    SetTreble(f64),
    ToggleAutoPreamp,
    SetGraphicBand {
        index: usize,
        gain_db: f64,
    },
    ResetGraphicFlat,
    SelectBand(usize),
    AddBand,
    RemoveSelectedBand,
    SetBandType {
        index: usize,
        kind: EqualizerBandType,
    },
    SetBandFreq {
        index: usize,
        freq_hz: f64,
    },
    SetBandGain {
        index: usize,
        gain_db: f64,
    },
    SetBandQ {
        index: usize,
        q: f64,
    },
    ToggleBandEnabled(usize),
    SetPreamp(f64),
    ToggleAb,
    ImportApoText(String),
    SetProblem(Option<String>),
}

/// Side effects emitted as data by [`EqualizerMachine::step`].
#[derive(Debug, Clone, PartialEq)]
pub enum EqualizerEffect {
    Show,
    Hide,
    ApplyAudio(Option<Equalizer>),
    PersistStore,
    PublishSummary(EqualizerSummary),
}

const DEFAULT_FALLBACK_BAND: EqualizerBand =
    EqualizerBand::new(EqualizerBandType::Peak, 1_000.0, 0.0, 1.0);

/// Pure state machine coordinating presets, per-output profiles, A/B comparison, and edits.
#[derive(Debug, Clone)]
pub struct EqualizerMachine {
    phase: EqualizerPhase,
    output: OutputState,
    built_ins: Vec<EqPreset>,
    store: EqualizerStore,
    problem: Option<String>,
}

impl EqualizerMachine {
    /// Creates a new hidden machine loaded with `store`.
    #[must_use]
    pub fn new(store: EqualizerStore) -> Self {
        Self {
            phase: EqualizerPhase::Hidden,
            output: OutputState::Disconnected,
            built_ins: built_in_presets(),
            store,
            problem: None,
        }
    }

    #[must_use]
    pub const fn phase(&self) -> &EqualizerPhase {
        &self.phase
    }

    #[must_use]
    pub const fn is_open(&self) -> bool {
        matches!(self.phase, EqualizerPhase::Open { .. })
    }

    #[must_use]
    pub const fn output(&self) -> &OutputState {
        &self.output
    }

    #[must_use]
    pub const fn store(&self) -> &EqualizerStore {
        &self.store
    }

    #[must_use]
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Returns the classified output device kind for the connected endpoint, if any.
    #[must_use]
    pub fn output_kind(&self) -> Option<AudioOutputKind> {
        match &self.output {
            OutputState::Connected {
                name, transport, ..
            } => Some(AudioOutputKind::classify(name, transport)),
            OutputState::Disconnected => None,
        }
    }

    /// Returns all available presets (built-in followed by user-imported custom presets).
    #[must_use]
    pub fn all_presets(&self) -> Vec<&EqPreset> {
        self.built_ins
            .iter()
            .chain(self.store.custom_presets.iter())
            .collect()
    }

    /// Returns presets visible under the active [`PresetFilter`] and connected output.
    #[must_use]
    pub fn visible_presets(&self) -> Vec<&EqPreset> {
        let filter = match self.phase {
            EqualizerPhase::Open { preset_filter, .. } => preset_filter,
            EqualizerPhase::Hidden => PresetFilter::Smart,
        };
        let Some(kind) = self.output_kind() else {
            return self.all_presets();
        };
        if filter == PresetFilter::All {
            return self.all_presets();
        }
        let active_id = self.active_profile().map(|p| p.preset_id.as_str());
        self.all_presets()
            .into_iter()
            .filter(|p| preset_matches_output(p, kind) || active_id == Some(p.id.as_str()))
            .collect()
    }

    /// Finds a preset by ID, falling back to `"off"`.
    #[must_use]
    pub fn preset_by_id(&self, id: &str) -> Option<&EqPreset> {
        self.built_ins
            .iter()
            .chain(self.store.custom_presets.iter())
            .find(|p| p.id == id)
    }

    /// Returns the active output device's profile, if an output is connected.
    #[must_use]
    pub fn active_profile(&self) -> Option<&DeviceEqProfile> {
        match &self.output {
            OutputState::Disconnected => None,
            OutputState::Connected { id, .. } => self.store.devices.get(id),
        }
    }

    fn active_profile_mut(&mut self) -> Option<&mut DeviceEqProfile> {
        match &self.output {
            OutputState::Disconnected => None,
            OutputState::Connected { id, name, .. } => {
                let entry = self.store.devices.entry(id.clone()).or_default();
                entry.device_name.clone_from(name);
                Some(entry)
            }
        }
    }

    fn ensure_custom_bands_seeded(&mut self) -> bool {
        let seeded = match self.active_profile() {
            Some(p) if p.mode == EqMode::Parametric => return true,
            Some(p) => self.compose_profile(p),
            None => return false,
        };
        if let Some(profile) = self.active_profile_mut() {
            if let Some(eq) = seeded
                && !eq.bands.is_empty()
            {
                profile.custom_preamp_db = eq.preamp;
                profile.custom_bands = eq.bands;
            } else {
                profile.custom_preamp_db = 0.0;
                profile.custom_bands = vec![DEFAULT_FALLBACK_BAND];
            }
            profile.extra_bass_db = 0.0;
            profile.treble_db = 0.0;
            profile.mode = EqMode::Parametric;
            self.clamp_selected_band();
            true
        } else {
            false
        }
    }

    fn clamp_selected_band(&mut self) {
        let len = self.active_profile().map_or(0, |p| p.custom_bands.len());
        if let EqualizerPhase::Open { selected_band, .. } = &mut self.phase {
            *selected_band = match (*selected_band, len) {
                (_, 0) => None,
                (Some(idx), n) => Some(idx.min(n - 1)),
                (None, _) => None,
            };
        }
    }

    fn set_feedback(&mut self, banner: Option<FeedbackBanner>) {
        if let EqualizerPhase::Open { feedback, .. } = &mut self.phase {
            *feedback = banner;
        }
    }

    fn emit_change(&self) -> Vec<EqualizerEffect> {
        vec![
            EqualizerEffect::ApplyAudio(self.compose_equalizer()),
            EqualizerEffect::PersistStore,
            EqualizerEffect::PublishSummary(self.summary()),
        ]
    }

    fn open_window(&mut self) -> Vec<EqualizerEffect> {
        let tab = self.active_profile().map_or(EqMode::Preset, |p| p.mode);
        let selected_band = if tab == EqMode::Parametric {
            self.active_profile()
                .filter(|p| !p.custom_bands.is_empty())
                .map(|_| 0)
        } else {
            None
        };
        self.phase = EqualizerPhase::Open {
            tab,
            preset_filter: PresetFilter::Smart,
            selected_band,
            ab_slot: AbSlot::A,
            feedback: None,
        };
        self.clamp_selected_band();
        vec![EqualizerEffect::Show]
    }

    /// Drives one total transition and returns emitted effects as data.
    pub fn step(&mut self, event: EqualizerEvent) -> Vec<EqualizerEffect> {
        match event {
            EqualizerEvent::ToggleOpen => {
                if self.is_open() {
                    self.phase = EqualizerPhase::Hidden;
                    vec![EqualizerEffect::Hide]
                } else {
                    self.open_window()
                }
            }
            EqualizerEvent::Open => {
                if self.is_open() {
                    return Vec::new();
                }
                self.open_window()
            }
            EqualizerEvent::Close => {
                if !self.is_open() {
                    return Vec::new();
                }
                self.phase = EqualizerPhase::Hidden;
                vec![EqualizerEffect::Hide]
            }
            EqualizerEvent::SetTab(next_tab) => {
                if !self.is_open() {
                    return Vec::new();
                }
                let next_selected = if next_tab == EqMode::Parametric {
                    let seeded = self.ensure_custom_bands_seeded();
                    if seeded {
                        let len = self.active_profile().map_or(0, |p| p.custom_bands.len());
                        match self.phase {
                            EqualizerPhase::Open {
                                selected_band: Some(idx),
                                ..
                            } if idx < len => Some(idx),
                            _ if len > 0 => Some(0),
                            _ => None,
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let EqualizerPhase::Open {
                    tab,
                    selected_band,
                    feedback,
                    ..
                } = &mut self.phase
                {
                    *tab = next_tab;
                    *selected_band = next_selected;
                    *feedback = None;
                }
                self.clamp_selected_band();
                if next_tab == EqMode::Parametric {
                    return self.emit_change();
                }
                if let Some(profile) = self.active_profile_mut() {
                    profile.mode = next_tab;
                    return self.emit_change();
                }
                Vec::new()
            }
            EqualizerEvent::TogglePresetFilter => {
                if let EqualizerPhase::Open { preset_filter, .. } = &mut self.phase {
                    *preset_filter = match *preset_filter {
                        PresetFilter::Smart => PresetFilter::All,
                        PresetFilter::All => PresetFilter::Smart,
                    };
                }
                Vec::new()
            }
            EqualizerEvent::SetOutput(next_output) => {
                if self.output == next_output {
                    return Vec::new();
                }
                self.output = next_output;
                if let EqualizerPhase::Open { preset_filter, .. } = &mut self.phase {
                    *preset_filter = PresetFilter::Smart;
                }
                if let OutputState::Connected { id, name, .. } = &self.output {
                    let entry = self.store.devices.entry(id.clone()).or_default();
                    entry.device_name.clone_from(name);
                }
                self.clamp_selected_band();
                vec![
                    EqualizerEffect::ApplyAudio(self.compose_equalizer()),
                    EqualizerEffect::PublishSummary(self.summary()),
                ]
            }
            EqualizerEvent::SelectPreset(id) => {
                let valid_id = self
                    .preset_by_id(&id)
                    .map_or_else(|| "off".to_owned(), |p| p.id.clone());
                let Some(profile) = self.active_profile_mut() else {
                    self.set_feedback(Some(FeedbackBanner::Error(
                        "No audio output device connected".to_owned(),
                    )));
                    return Vec::new();
                };
                profile.preset_id = valid_id;
                profile.mode = EqMode::Preset;
                profile.bypass = false;
                if let EqualizerPhase::Open {
                    selected_band,
                    ab_slot,
                    feedback,
                    ..
                } = &mut self.phase
                {
                    *selected_band = None;
                    *ab_slot = AbSlot::A;
                    *feedback = None;
                }
                self.emit_change()
            }
            EqualizerEvent::ToggleBypass => {
                let Some(profile) = self.active_profile_mut() else {
                    return Vec::new();
                };
                profile.bypass = !profile.bypass;
                self.emit_change()
            }
            EqualizerEvent::SetExtraBass(db) => {
                let clamped = clamp_step(db, 0.0, 12.0, 2.0);
                let Some(profile) = self.active_profile_mut() else {
                    return Vec::new();
                };
                profile.extra_bass_db = clamped;
                profile.bypass = false;
                self.emit_change()
            }
            EqualizerEvent::SetTreble(db) => {
                let clamped = clamp_step(db, -6.0, 6.0, 2.0);
                let Some(profile) = self.active_profile_mut() else {
                    return Vec::new();
                };
                profile.treble_db = clamped;
                profile.bypass = false;
                self.emit_change()
            }
            EqualizerEvent::ToggleAutoPreamp => {
                let Some(profile) = self.active_profile_mut() else {
                    return Vec::new();
                };
                profile.auto_preamp = !profile.auto_preamp;
                self.emit_change()
            }
            EqualizerEvent::SetGraphicBand { index, gain_db } => {
                let Some(profile) = self.active_profile_mut() else {
                    return Vec::new();
                };
                if let Some(slot) = profile.graphic_gains.get_mut(index) {
                    *slot = clamp_step(gain_db, -12.0, 12.0, 2.0);
                    profile.mode = EqMode::Graphic;
                    profile.bypass = false;
                    return self.emit_change();
                }
                Vec::new()
            }
            EqualizerEvent::ResetGraphicFlat => {
                let Some(profile) = self.active_profile_mut() else {
                    return Vec::new();
                };
                profile.graphic_gains = [0.0; 10];
                profile.mode = EqMode::Graphic;
                self.emit_change()
            }
            EqualizerEvent::SelectBand(idx) => {
                let len = self.active_profile().map_or(0, |p| p.custom_bands.len());
                if idx < len
                    && let EqualizerPhase::Open { selected_band, .. } = &mut self.phase
                {
                    *selected_band = Some(idx);
                }
                Vec::new()
            }
            EqualizerEvent::AddBand => {
                if !self.ensure_custom_bands_seeded() {
                    return Vec::new();
                }
                let added_idx = if let Some(profile) = self.active_profile_mut() {
                    if profile.custom_bands.len() >= Equalizer::MAX_BANDS {
                        None
                    } else {
                        profile.custom_bands.push(DEFAULT_FALLBACK_BAND);
                        profile.bypass = false;
                        Some(profile.custom_bands.len() - 1)
                    }
                } else {
                    None
                };
                if let Some(idx) = added_idx {
                    if let EqualizerPhase::Open { selected_band, .. } = &mut self.phase {
                        *selected_band = Some(idx);
                    }
                    self.emit_change()
                } else {
                    self.set_feedback(Some(FeedbackBanner::Error(format!(
                        "Maximum of {} bands reached",
                        Equalizer::MAX_BANDS
                    ))));
                    Vec::new()
                }
            }
            EqualizerEvent::RemoveSelectedBand => {
                let sel = match self.phase {
                    EqualizerPhase::Open { selected_band, .. } => selected_band,
                    EqualizerPhase::Hidden => return Vec::new(),
                };
                let Some(idx) = sel else {
                    return Vec::new();
                };
                if let Some(profile) = self.active_profile_mut()
                    && idx < profile.custom_bands.len()
                {
                    profile.custom_bands.remove(idx);
                    self.clamp_selected_band();
                    return self.emit_change();
                }
                Vec::new()
            }
            EqualizerEvent::SetBandType { index, kind } => {
                if !self.ensure_custom_bands_seeded() {
                    return Vec::new();
                }
                if let Some(profile) = self.active_profile_mut()
                    && let Some(band) = profile.custom_bands.get_mut(index)
                {
                    band.kind = kind;
                    profile.bypass = false;
                    return self.emit_change();
                }
                Vec::new()
            }
            EqualizerEvent::SetBandFreq { index, freq_hz } => {
                if !self.ensure_custom_bands_seeded() {
                    return Vec::new();
                }
                let f = clamp_finite(
                    freq_hz.round(),
                    EqualizerBand::MIN_FREQ_HZ,
                    EqualizerBand::MAX_FREQ_HZ,
                    1_000.0,
                );
                if let Some(profile) = self.active_profile_mut()
                    && let Some(band) = profile.custom_bands.get_mut(index)
                {
                    band.frequency = f;
                    profile.bypass = false;
                    return self.emit_change();
                }
                Vec::new()
            }
            EqualizerEvent::SetBandGain { index, gain_db } => {
                if !self.ensure_custom_bands_seeded() {
                    return Vec::new();
                }
                let g = clamp_step(
                    gain_db,
                    EqualizerBand::MIN_GAIN_DB,
                    EqualizerBand::MAX_GAIN_DB,
                    10.0,
                );
                if let Some(profile) = self.active_profile_mut()
                    && let Some(band) = profile.custom_bands.get_mut(index)
                {
                    band.gain = g;
                    profile.bypass = false;
                    return self.emit_change();
                }
                Vec::new()
            }
            EqualizerEvent::SetBandQ { index, q } => {
                if !self.ensure_custom_bands_seeded() {
                    return Vec::new();
                }
                let clamped = if q.is_finite() {
                    ((q * 100.0).round() / 100.0).clamp(EqualizerBand::MIN_Q, EqualizerBand::MAX_Q)
                } else {
                    EqualizerBand::default_q()
                };
                if let Some(profile) = self.active_profile_mut()
                    && let Some(band) = profile.custom_bands.get_mut(index)
                {
                    band.q = clamped;
                    profile.bypass = false;
                    return self.emit_change();
                }
                Vec::new()
            }
            EqualizerEvent::ToggleBandEnabled(index) => {
                if !self.ensure_custom_bands_seeded() {
                    return Vec::new();
                }
                if let Some(profile) = self.active_profile_mut()
                    && let Some(band) = profile.custom_bands.get_mut(index)
                {
                    band.enabled = !band.enabled;
                    return self.emit_change();
                }
                Vec::new()
            }
            EqualizerEvent::SetPreamp(db) => {
                if !self.ensure_custom_bands_seeded() {
                    return Vec::new();
                }
                let clamped = clamp_step(
                    db,
                    EqualizerBand::MIN_GAIN_DB,
                    EqualizerBand::MAX_GAIN_DB,
                    10.0,
                );
                if let Some(profile) = self.active_profile_mut() {
                    profile.custom_preamp_db = clamped;
                    profile.auto_preamp = false;
                    return self.emit_change();
                }
                Vec::new()
            }
            EqualizerEvent::ToggleAb => {
                let Some(profile) = self.active_profile_mut() else {
                    return Vec::new();
                };
                let current = profile.snapshot();
                let Some(other) = profile.ab_slot_b.clone() else {
                    profile.ab_slot_b = Some(current);
                    self.set_feedback(Some(FeedbackBanner::Info(
                        "Saved slot B; tweak and press A/B to compare".to_owned(),
                    )));
                    return vec![EqualizerEffect::PersistStore];
                };
                profile.apply_snapshot(&other);
                profile.ab_slot_b = Some(current);
                if let EqualizerPhase::Open { ab_slot, .. } = &mut self.phase {
                    *ab_slot = match *ab_slot {
                        AbSlot::A => AbSlot::B,
                        AbSlot::B => AbSlot::A,
                    };
                }
                self.clamp_selected_band();
                self.emit_change()
            }
            EqualizerEvent::ImportApoText(raw) => match parse_apo_text(&raw) {
                Ok((preamp, bands)) => {
                    let count = bands.len();
                    let label = match &self.output {
                        OutputState::Connected { name, .. } => format!("{name} (AutoEQ)"),
                        OutputState::Disconnected => "Imported EQ".to_owned(),
                    };
                    let id = format!("custom-{}", self.store.custom_presets.len() + 1);
                    self.store.custom_presets.push(EqPreset {
                        id: id.clone(),
                        name: label.clone(),
                        category: PresetCategory::Custom,
                        summary: format!("{count} imported AutoEQ filters"),
                        preamp,
                        bands,
                        built_in: false,
                    });
                    if let Some(profile) = self.active_profile_mut() {
                        profile.preset_id = id;
                        profile.mode = EqMode::Preset;
                        profile.bypass = false;
                    }
                    self.set_feedback(Some(FeedbackBanner::Info(format!(
                        "Imported {count} filters as {label}"
                    ))));
                    self.emit_change()
                }
                Err(err) => {
                    self.set_feedback(Some(FeedbackBanner::Error(err)));
                    Vec::new()
                }
            },
            EqualizerEvent::SetProblem(prob) => {
                if self.problem == prob {
                    return Vec::new();
                }
                self.problem = prob;
                vec![EqualizerEffect::PublishSummary(self.summary())]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::{EqMode, EqualizerEvent, EqualizerMachine, OutputState};
    use crate::storage::EqualizerStore;

    fn hd6xx() -> OutputState {
        OutputState::Connected {
            id: "hd6xx-uid".to_owned(),
            name: "Sennheiser HD 6XX".to_owned(),
            transport: "usb".to_owned(),
        }
    }

    fn speakers() -> OutputState {
        OutputState::Connected {
            id: "mbp-uid".to_owned(),
            name: "MacBook Pro Speakers".to_owned(),
            transport: "builtin".to_owned(),
        }
    }

    #[tear_pbt::test]
    fn per_output_auto_switching_and_invariants() {
        property(gens::constant(()), |_cx, ()| {
            let mut m = EqualizerMachine::new(EqualizerStore::default());
            prop_assert!(m.check_invariants().is_ok());

            let _ = m.step(EqualizerEvent::SetOutput(hd6xx()));
            let _ = m.step(EqualizerEvent::SelectPreset("hd6xx-harman".to_owned()));
            prop_assert!(m.compose_equalizer().is_some());
            prop_assert_eq!(m.summary().preset_id, "hd6xx-harman");
            prop_assert!(m.check_invariants().is_ok());

            let _ = m.step(EqualizerEvent::SetOutput(speakers()));
            prop_assert!(m.compose_equalizer().is_none());
            prop_assert_eq!(m.summary().preset_id, "off");

            let _ = m.step(EqualizerEvent::SelectPreset("macbook-balanced".to_owned()));
            prop_assert!(m.compose_equalizer().is_some());
            prop_assert_eq!(m.summary().preset_id, "macbook-balanced");

            let _ = m.step(EqualizerEvent::SetOutput(hd6xx()));
            prop_assert_eq!(m.summary().preset_id, "hd6xx-harman");
            prop_assert!(m.check_invariants().is_ok());

            let _ = m.step(EqualizerEvent::ToggleBypass);
            prop_assert!(m.compose_equalizer().is_none());
            prop_assert!(m.summary().bypassed);
            prop_assert!(m.check_invariants().is_ok());
        })
        .check();
    }

    #[tear_pbt::test]
    fn tabs_ab_and_autoeq_import_preserve_invariants() {
        property(gens::constant(()), |_cx, ()| {
            let mut m = EqualizerMachine::new(EqualizerStore::default());
            let _ = m.step(EqualizerEvent::Open);
            let _ = m.step(EqualizerEvent::SetOutput(hd6xx()));
            let _ = m.step(EqualizerEvent::SelectPreset("hd6xx-harman".to_owned()));
            let _ = m.step(EqualizerEvent::SetTab(EqMode::Graphic));
            let _ = m.step(EqualizerEvent::SetGraphicBand {
                index: 1,
                gain_db: 4.5,
            });
            prop_assert!(m.check_invariants().is_ok());
            prop_assert!(m.compose_equalizer().is_some());

            let _ = m.step(EqualizerEvent::SetTab(EqMode::Parametric));
            let _ = m.step(EqualizerEvent::AddBand);
            let _ = m.step(EqualizerEvent::ToggleAb);
            let _ = m.step(EqualizerEvent::RemoveSelectedBand);
            prop_assert!(m.check_invariants().is_ok());

            let apo = "Preamp: -3.2 dB\nFilter 1: ON PK Fc 120 Hz Gain 3.0 dB Q 1.0";
            let _ = m.step(EqualizerEvent::ImportApoText(apo.to_owned()));
            prop_assert!(m.check_invariants().is_ok());
            prop_assert_eq!(m.store().custom_presets.len(), 1);
            prop_assert!(m.compose_equalizer().is_some());

            let _ = m.step(EqualizerEvent::ImportApoText("not valid".to_owned()));
            prop_assert!(m.check_invariants().is_ok());
            prop_assert_eq!(m.store().custom_presets.len(), 1);
        })
        .check();
    }
}
