//! Pure-Rust RBJ biquad parametric equalizer and peak limiter DSP.

use std::sync::Mutex;

use gary_types::{BiquadCoeffs, Equalizer, EqualizerBand};

const MAX_BANDS: usize = Equalizer::MAX_BANDS;
pub(super) const MAX_CH: usize = 8;
const LIMITER_CEILING: f32 = 0.891;
const LIMITER_RELEASE_SECS: f64 = 0.2;
const DENORMAL_FLOOR: f64 = 1e-24;

#[inline]
fn flush_denormal(value: f64) -> f64 {
    if value.abs() < DENORMAL_FLOOR {
        0.0
    } else {
        value
    }
}

#[derive(Clone, Copy)]
pub(super) struct EqStage {
    band_count: usize,
    preamp: f64,
    release: f32,
    biquads: [BiquadCoeffs; MAX_BANDS],
    pub(super) generation: u64,
}

impl EqStage {
    pub(super) const FLAT: Self = Self {
        band_count: 0,
        preamp: 1.0,
        release: 1.0,
        biquads: [BiquadCoeffs::IDENTITY; MAX_BANDS],
        generation: 0,
    };

    pub(super) fn build(eq: Option<&Equalizer>, sample_rate: f64, generation: u64) -> Self {
        let mut s = Self {
            preamp: eq
                .map(|e| e.preamp)
                .filter(|p| p.is_finite())
                .map_or(1.0, |db| {
                    10.0_f64.powf(
                        db.clamp(EqualizerBand::MIN_GAIN_DB, EqualizerBand::MAX_GAIN_DB) / 20.0,
                    )
                }),
            release: (1.0 - (-1.0 / (LIMITER_RELEASE_SECS * sample_rate.max(1.0))).exp()) as f32,
            generation,
            ..Self::FLAT
        };
        if let Some(eq) = eq {
            for (dst, band) in s.biquads.iter_mut().zip(eq.bands.iter().take(MAX_BANDS)) {
                *dst = BiquadCoeffs::from_band(band, sample_rate);
                s.band_count += 1;
            }
        }
        s
    }
}

pub(super) struct DspState {
    stage: EqStage,
    history: [[[f64; 2]; MAX_BANDS]; MAX_CH],
    envelope: f32,
}

impl DspState {
    pub(super) const fn new() -> Self {
        Self {
            stage: EqStage::FLAT,
            history: [[[0.0; 2]; MAX_BANDS]; MAX_CH],
            envelope: 1.0,
        }
    }

    pub(super) fn prepare(&mut self, pending: &Mutex<EqStage>) {
        if let Ok(next) = pending.try_lock()
            && next.generation != self.stage.generation
        {
            if next.band_count != self.stage.band_count {
                self.history = [[[0.0; 2]; MAX_BANDS]; MAX_CH];
            }
            self.stage = *next;
        }
    }

    pub(super) fn is_active(&self) -> bool {
        self.stage.band_count > 0 || (self.stage.preamp - 1.0).abs() > f64::EPSILON
    }

    fn filter_sample(&mut self, sample: f32, ch: usize) -> f32 {
        let Some(ch_hist) = self.history.get_mut(ch) else {
            return sample;
        };
        let input = if sample.is_finite() {
            f64::from(sample)
        } else {
            0.0
        };
        let mut v = input * self.stage.preamp;
        let bands = self.stage.band_count.min(MAX_BANDS);
        for (bq, st) in self
            .stage
            .biquads
            .iter()
            .take(bands)
            .zip(ch_hist.iter_mut().take(bands))
        {
            let [b0, b1, b2, a1, a2] = bq.0;
            let y = flush_denormal(b0 * v + st[0]);
            st[0] = flush_denormal(b1 * v - a1 * y + st[1]);
            st[1] = flush_denormal(b2 * v - a2 * y);
            v = y;
        }
        if v.is_finite() { v as f32 } else { 0.0 }
    }

    fn limit(&mut self, peak: f32) -> f32 {
        let target = if peak.is_finite() && peak > LIMITER_CEILING {
            LIMITER_CEILING / peak
        } else {
            1.0
        };
        self.envelope = if target < self.envelope {
            target
        } else {
            self.envelope + (target - self.envelope) * self.stage.release
        };
        self.envelope
    }

    pub(super) fn process_frame(
        &mut self,
        samples: &[f32],
        base: usize,
        width: usize,
        active: bool,
    ) -> ([f32; MAX_CH], f32) {
        let (mut frame, mut peak) = ([0.0f32; MAX_CH], 0.0f32);
        for (ch, slot) in frame.iter_mut().take(width).enumerate() {
            let s = samples.get(base + ch).copied().unwrap_or(0.0);
            let f = if active { self.filter_sample(s, ch) } else { s };
            *slot = f;
            peak = peak.max(f.abs());
        }
        let level = if active { self.limit(peak) } else { 1.0 };
        (frame, level)
    }
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::{DspState, EqStage, LIMITER_CEILING, MAX_BANDS};
    use gary_types::{BiquadCoeffs, Equalizer, EqualizerBand, EqualizerBandType};

    fn response_db(eq: &Equalizer, freq_hz: f64, sample_rate: f64) -> f64 {
        let mut db = if eq.preamp.is_finite() {
            eq.preamp
        } else {
            0.0
        };
        for band in eq.bands.iter().take(MAX_BANDS) {
            db += BiquadCoeffs::from_band(band, sample_rate).magnitude_db(freq_hz, sample_rate);
        }
        db
    }

    #[tear_pbt::test]
    fn peak_matches_requested_gain_at_center_freq() {
        property(
            gens::tuple((
                gens::u16_range(60..=10_000).map(f64::from),
                gens::i8_range(-18..=18).map(f64::from),
                gens::u8_range(5..=60).map(|n| f64::from(n) / 10.0),
            )),
            |_cx, (freq, gain, q)| {
                let band = EqualizerBand::new(EqualizerBandType::Peak, freq, gain, q);
                let db = BiquadCoeffs::from_band(&band, 48_000.0).magnitude_db(freq, 48_000.0);
                prop_assert!(
                    (db - gain).abs() < 0.05,
                    "peak mismatch at {freq}Hz gain={gain} q={q}: got {db}"
                );
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn shelves_and_passes_match_expected_response() {
        let low = EqualizerBand::new(EqualizerBandType::LowShelf, 120.0, 6.0, 0.707);
        let high = EqualizerBand::new(EqualizerBandType::HighShelf, 6_000.0, -5.0, 0.707);
        let hp = EqualizerBand::new(EqualizerBandType::HighPass, 120.0, 0.0, 0.707);
        let lp = EqualizerBand::new(EqualizerBandType::LowPass, 4_000.0, 0.0, 0.707);
        property(gens::constant(48_000.0_f64), |_cx, sr| {
            let low_dc = BiquadCoeffs::from_band(&low, sr).magnitude_db(10.0, sr);
            let low_hi = BiquadCoeffs::from_band(&low, sr).magnitude_db(10_000.0, sr);
            prop_assert!((low_dc - 6.0).abs() < 0.25);
            prop_assert!(low_hi.abs() < 0.15);

            let high_lo = BiquadCoeffs::from_band(&high, sr).magnitude_db(50.0, sr);
            let high_hi = BiquadCoeffs::from_band(&high, sr).magnitude_db(20_000.0, sr);
            prop_assert!(high_lo.abs() < 0.15);
            prop_assert!((high_hi + 5.0).abs() < 0.35);

            let hp_sub = BiquadCoeffs::from_band(&hp, sr).magnitude_db(20.0, sr);
            let hp_pass = BiquadCoeffs::from_band(&hp, sr).magnitude_db(2_000.0, sr);
            prop_assert!(hp_sub < -25.0);
            prop_assert!(hp_pass.abs() < 0.2);

            let lp_pass = BiquadCoeffs::from_band(&lp, sr).magnitude_db(200.0, sr);
            let lp_stop = BiquadCoeffs::from_band(&lp, sr).magnitude_db(16_000.0, sr);
            prop_assert!(lp_pass.abs() < 0.2);
            prop_assert!(lp_stop < -20.0);

            let disabled = Equalizer {
                preamp: 0.0,
                bands: vec![EqualizerBand {
                    enabled: false,
                    ..low
                }],
            };
            prop_assert!(response_db(&disabled, 20.0, sr).abs() < 1e-9);
        })
        .check();
    }

    #[tear_pbt::test]
    fn limiter_clamps_peaks_and_handles_hostile_samples() {
        let eq = Equalizer {
            preamp: 12.0,
            bands: vec![EqualizerBand::new(
                EqualizerBandType::Peak,
                1_000.0,
                12.0,
                0.707,
            )],
        };
        let pending = std::sync::Mutex::new(EqStage::build(Some(&eq), 48_000.0, 1));
        property(
            gens::constant_from([0.9_f32, 2.5, f32::NAN, f32::INFINITY, -f32::INFINITY]),
            |_cx, amp| {
                let mut dsp = DspState::new();
                dsp.prepare(&pending);
                let input = [amp, -amp];
                let (frame, level) = dsp.process_frame(&input, 0, 2, true);
                prop_assert!(level.is_finite() && (0.0..=1.0).contains(&level));
                for sample in frame.iter().take(2) {
                    let out = *sample * level;
                    prop_assert!(out.is_finite());
                    prop_assert!(out.abs() <= LIMITER_CEILING + 0.002);
                }
            },
        )
        .check();
    }
}
