//! Equalizer curve composition, summary generation, and invariant checking helpers.

use gary_types::{
    Equalizer, EqualizerBand, EqualizerBandType, EqualizerSummary, InvariantViolation, ensure,
};

use crate::dsp_math::{GRAPHIC_FREQS, GRAPHIC_Q, compute_auto_preamp};
use crate::state::{EqualizerMachine, EqualizerPhase};
use crate::storage::{DeviceEqProfile, EqMode};

impl EqualizerMachine {
    /// Resolves the effective `(preamp, bands)` for curve rendering even when bypassed.
    #[must_use]
    pub fn preview_equalizer(&self) -> Option<Equalizer> {
        let profile = self.active_profile()?;
        self.compose_profile(profile)
    }

    /// Resolves the live [`Equalizer`] to send to CoreAudio (`None` when disconnected, off, or bypassed).
    #[must_use]
    pub fn compose_equalizer(&self) -> Option<Equalizer> {
        let profile = self.active_profile()?;
        if profile.bypass {
            return None;
        }
        self.compose_profile(profile).filter(Equalizer::is_active)
    }

    pub(crate) fn compose_profile(&self, profile: &DeviceEqProfile) -> Option<Equalizer> {
        let (base_preamp, mut bands) = match profile.mode {
            EqMode::Preset => {
                let preset = self.preset_by_id(&profile.preset_id)?;
                (preset.preamp, preset.bands.clone())
            }
            EqMode::Graphic => {
                let mut gbands = Vec::with_capacity(GRAPHIC_FREQS.len());
                for (freq, &gain) in GRAPHIC_FREQS.iter().zip(profile.graphic_gains.iter()) {
                    if gain.abs() > 0.01 {
                        gbands.push(EqualizerBand::new(
                            EqualizerBandType::Peak,
                            *freq,
                            gain,
                            GRAPHIC_Q,
                        ));
                    }
                }
                (0.0, gbands)
            }
            EqMode::Parametric => (profile.custom_preamp_db, profile.custom_bands.clone()),
        };

        if profile.extra_bass_db > 0.0 && bands.len() < Equalizer::MAX_BANDS {
            bands.push(EqualizerBand::new(
                EqualizerBandType::LowShelf,
                100.0,
                profile.extra_bass_db,
                0.7,
            ));
        }
        if profile.treble_db.abs() > 0.01 && bands.len() < Equalizer::MAX_BANDS {
            bands.push(EqualizerBand::new(
                EqualizerBandType::HighShelf,
                8_000.0,
                profile.treble_db,
                0.7,
            ));
        }

        let preamp = if profile.auto_preamp && !bands.is_empty() {
            match profile.mode {
                EqMode::Preset => base_preamp.min(compute_auto_preamp(&bands)),
                EqMode::Graphic | EqMode::Parametric => compute_auto_preamp(&bands),
            }
        } else {
            base_preamp
        };

        Some(Equalizer {
            preamp: preamp.clamp(EqualizerBand::MIN_GAIN_DB, EqualizerBand::MAX_GAIN_DB),
            bands,
        })
    }

    /// Produces the compact summary published onto `AudioSnapshot.eq_summary`.
    #[must_use]
    pub fn summary(&self) -> EqualizerSummary {
        let Some(profile) = self.active_profile() else {
            return EqualizerSummary {
                preset_id: "off".to_owned(),
                preset_name: "No output".to_owned(),
                active: false,
                bypassed: false,
                problem: self.problem().map(ToOwned::to_owned),
            };
        };
        let (preset_id, preset_name) = match profile.mode {
            EqMode::Preset => {
                let name = self
                    .preset_by_id(&profile.preset_id)
                    .map_or("Off", |p| p.name.as_str());
                (profile.preset_id.clone(), name.to_owned())
            }
            EqMode::Graphic => ("graphic".to_owned(), "10-Band".to_owned()),
            EqMode::Parametric => ("parametric".to_owned(), "Parametric".to_owned()),
        };
        let active = self.compose_equalizer().is_some();
        EqualizerSummary {
            preset_id,
            preset_name,
            active,
            bypassed: profile.bypass,
            problem: self.problem().map(ToOwned::to_owned),
        }
    }

    /// Verifies state-machine invariants across window phase, profiles, and presets.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        if let EqualizerPhase::Open {
            selected_band: Some(idx),
            ..
        } = self.phase()
        {
            let count = self.active_profile().map_or(0, |p| p.custom_bands.len());
            ensure(*idx < count, "EqualizerMachine", || {
                format!("selected_band {idx} out of range for {count} custom bands")
            })?;
        }
        for (id, profile) in &self.store().devices {
            ensure(
                (0.0..=12.0).contains(&profile.extra_bass_db) && profile.extra_bass_db.is_finite(),
                "EqualizerMachine",
                || format!("device {id} extra_bass_db out of range"),
            )?;
            ensure(
                (-6.0..=6.0).contains(&profile.treble_db) && profile.treble_db.is_finite(),
                "EqualizerMachine",
                || format!("device {id} treble_db out of range"),
            )?;
            ensure(
                profile.custom_bands.len() <= Equalizer::MAX_BANDS,
                "EqualizerMachine",
                || format!("device {id} has too many custom bands"),
            )?;
            for band in &profile.custom_bands {
                ensure(band.validate().is_ok(), "EqualizerMachine", || {
                    format!("device {id} has invalid band {band:?}")
                })?;
            }
        }
        Ok(())
    }
}
