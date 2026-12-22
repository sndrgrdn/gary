//! Persistent per-output equalizer profiles and custom presets stored at `~/.config/gary/equalizer.json`.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use gary_types::{Equalizer, EqualizerBand};
use serde::{Deserialize, Serialize};

use crate::presets::EqPreset;

/// Active editing mode and visible tab for an output device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EqMode {
    #[default]
    Preset,
    Graphic,
    Parametric,
}

impl EqMode {
    pub const ALL: [Self; 3] = [Self::Preset, Self::Graphic, Self::Parametric];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Preset => "Presets",
            Self::Graphic => "10-Band",
            Self::Parametric => "Parametric",
        }
    }
}

pub(crate) fn clamp_finite(val: f64, min: f64, max: f64, fallback: f64) -> f64 {
    if val.is_finite() {
        val.clamp(min, max)
    } else {
        fallback
    }
}

pub(crate) fn clamp_step(val: f64, min: f64, max: f64, steps_per_unit: f64) -> f64 {
    if val.is_finite() {
        ((val * steps_per_unit).round() / steps_per_unit).clamp(min, max)
    } else {
        0.0
    }
}

/// Snapshot of an output profile's EQ tuning used for instant A/B comparisons.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqSnapshot {
    pub mode: EqMode,
    pub preset_id: String,
    pub extra_bass_db: f64,
    pub treble_db: f64,
    pub auto_preamp: bool,
    pub graphic_gains: [f64; 10],
    pub custom_preamp_db: f64,
    pub custom_bands: Vec<EqualizerBand>,
}

/// Per-output-device saved equalizer profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceEqProfile {
    #[serde(default)]
    pub device_name: String,
    #[serde(default = "default_preset_id")]
    pub preset_id: String,
    #[serde(default)]
    pub bypass: bool,
    #[serde(default)]
    pub extra_bass_db: f64,
    #[serde(default)]
    pub treble_db: f64,
    #[serde(default = "default_true")]
    pub auto_preamp: bool,
    #[serde(default)]
    pub mode: EqMode,
    #[serde(default)]
    pub graphic_gains: [f64; 10],
    #[serde(default)]
    pub custom_preamp_db: f64,
    #[serde(default)]
    pub custom_bands: Vec<EqualizerBand>,
    #[serde(default)]
    pub ab_slot_b: Option<EqSnapshot>,
}

fn default_preset_id() -> String {
    "off".to_owned()
}

const fn default_true() -> bool {
    true
}

impl Default for DeviceEqProfile {
    fn default() -> Self {
        Self {
            device_name: String::new(),
            preset_id: default_preset_id(),
            bypass: false,
            extra_bass_db: 0.0,
            treble_db: 0.0,
            auto_preamp: true,
            mode: EqMode::Preset,
            graphic_gains: [0.0; 10],
            custom_preamp_db: 0.0,
            custom_bands: Vec::new(),
            ab_slot_b: None,
        }
    }
}

impl DeviceEqProfile {
    /// Captures the active tuning fields into an A/B snapshot.
    #[must_use]
    pub fn snapshot(&self) -> EqSnapshot {
        EqSnapshot {
            mode: self.mode,
            preset_id: self.preset_id.clone(),
            extra_bass_db: self.extra_bass_db,
            treble_db: self.treble_db,
            auto_preamp: self.auto_preamp,
            graphic_gains: self.graphic_gains,
            custom_preamp_db: self.custom_preamp_db,
            custom_bands: self.custom_bands.clone(),
        }
    }

    /// Restores tuning fields from an A/B snapshot, preserving device metadata and bypass.
    pub fn apply_snapshot(&mut self, snap: &EqSnapshot) {
        self.mode = snap.mode;
        self.preset_id.clone_from(&snap.preset_id);
        self.extra_bass_db = snap.extra_bass_db;
        self.treble_db = snap.treble_db;
        self.auto_preamp = snap.auto_preamp;
        self.graphic_gains = snap.graphic_gains;
        self.custom_preamp_db = snap.custom_preamp_db;
        self.custom_bands.clone_from(&snap.custom_bands);
        self.sanitize();
    }

    /// Clamps numeric fields and truncates bands to safe ranges after loading from disk.
    pub fn sanitize(&mut self) {
        self.extra_bass_db = clamp_step(self.extra_bass_db, 0.0, 12.0, 2.0);
        self.treble_db = clamp_step(self.treble_db, -6.0, 6.0, 2.0);
        for g in &mut self.graphic_gains {
            *g = clamp_step(*g, -12.0, 12.0, 2.0);
        }
        self.custom_preamp_db = clamp_finite(
            self.custom_preamp_db,
            EqualizerBand::MIN_GAIN_DB,
            EqualizerBand::MAX_GAIN_DB,
            0.0,
        );
        self.custom_bands.truncate(Equalizer::MAX_BANDS);
        for band in &mut self.custom_bands {
            band.frequency = clamp_finite(
                band.frequency,
                EqualizerBand::MIN_FREQ_HZ,
                EqualizerBand::MAX_FREQ_HZ,
                1_000.0,
            );
            band.gain = clamp_finite(
                band.gain,
                EqualizerBand::MIN_GAIN_DB,
                EqualizerBand::MAX_GAIN_DB,
                0.0,
            );
            band.q = clamp_finite(
                band.q,
                EqualizerBand::MIN_Q,
                EqualizerBand::MAX_Q,
                EqualizerBand::default_q(),
            );
        }
    }
}

/// Persisted equalizer configuration containing all per-output profiles and custom presets.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqualizerStore {
    #[serde(default)]
    pub devices: BTreeMap<String, DeviceEqProfile>,
    #[serde(default)]
    pub custom_presets: Vec<EqPreset>,
}

impl EqualizerStore {
    /// Loads and sanitizes the store from disk, returning defaults if missing or unreadable.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return Self::default();
        };
        let Ok(mut store) = serde_json::from_slice::<Self>(&bytes) else {
            return Self::default();
        };
        for profile in store.devices.values_mut() {
            profile.sanitize();
        }
        store.custom_presets.retain(|p| {
            !p.id.is_empty()
                && !p.name.is_empty()
                && p.bands.len() <= Equalizer::MAX_BANDS
                && p.bands.iter().all(|b| b.validate().is_ok())
        });
        store
    }

    /// Saves the store atomically via sibling temp file and rename.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create equalizer config dir: {e}"))?;
        }
        let encoded = serde_json::to_vec_pretty(self)
            .map_err(|e| format!("failed to encode equalizer store: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, encoded).map_err(|e| format!("failed to write equalizer temp: {e}"))?;
        fs::rename(&tmp, path).map_err(|e| format!("failed to commit equalizer store: {e}"))
    }
}
