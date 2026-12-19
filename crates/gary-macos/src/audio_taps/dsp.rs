//! Pure-Rust RBJ biquad parametric equalizer and peak limiter DSP.

use std::sync::Mutex;

use gary_types::{Equalizer, EqualizerBand, EqualizerBandType};

const DEFAULT_Q: f64 = 0.707;
const MAX_BANDS: usize = Equalizer::MAX_BANDS;
pub(super) const MAX_CH: usize = 8;
const LIMITER_CEILING: f32 = 0.891;
const LIMITER_RELEASE_SECS: f64 = 0.2;

/// Normalized RBJ biquad `[b0, b1, b2, a1, a2]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Biquad([f64; 5]);

impl Biquad {
    const IDENTITY: Self = Self([1.0, 0.0, 0.0, 0.0, 0.0]);

    pub(super) fn from_band(band: &EqualizerBand, sample_rate: f64) -> Self {
        let nyq = sample_rate / 2.0;
        if !sample_rate.is_finite()
            || nyq <= 0.0
            || !band.frequency.is_finite()
            || band.frequency <= 0.0
            || band.frequency >= nyq
        {
            return Self::IDENTITY;
        }
        let gain = band.gain.filter(|g| g.is_finite()).unwrap_or(0.0);
        let q = band
            .q
            .filter(|q| q.is_finite() && *q > 0.0)
            .unwrap_or(DEFAULT_Q);
        let a = 10.0_f64.powf(gain / 40.0);
        let w = 2.0 * std::f64::consts::PI * band.frequency / sample_rate;
        let (cw, al) = (w.cos(), w.sin() / (2.0 * q));
        let (sh, p, m) = (2.0 * a.sqrt() * al, a + 1.0, a - 1.0);
        let (f, b) = match band.kind {
            EqualizerBandType::Peak => (
                [1.0 + al * a, -2.0 * cw, 1.0 - al * a],
                [1.0 + al / a, -2.0 * cw, 1.0 - al / a],
            ),
            EqualizerBandType::LowShelf => (
                [
                    a * (p - m * cw + sh),
                    2.0 * a * (m - p * cw),
                    a * (p - m * cw - sh),
                ],
                [p + m * cw + sh, -2.0 * (m + p * cw), p + m * cw - sh],
            ),
            EqualizerBandType::HighShelf => (
                [
                    a * (p + m * cw + sh),
                    -2.0 * a * (m + p * cw),
                    a * (p + m * cw - sh),
                ],
                [p - m * cw + sh, 2.0 * (m - p * cw), p - m * cw - sh],
            ),
        };
        if !b[0].is_finite() || b[0] == 0.0 {
            Self::IDENTITY
        } else {
            Self([
                f[0] / b[0],
                f[1] / b[0],
                f[2] / b[0],
                b[1] / b[0],
                b[2] / b[0],
            ])
        }
    }

    #[cfg(test)]
    fn decibels_at(self, frequency: f64, sample_rate: f64) -> f64 {
        let [b0, b1, b2, a1, a2] = self.0;
        let w = 2.0 * std::f64::consts::PI * frequency / sample_rate;
        let num =
            (b0 + b1 * w.cos() + b2 * (2.0 * w).cos()).hypot(b1 * w.sin() + b2 * (2.0 * w).sin());
        let den =
            (1.0 + a1 * w.cos() + a2 * (2.0 * w).cos()).hypot(a1 * w.sin() + a2 * (2.0 * w).sin());
        20.0 * (num / den).log10()
    }
}

#[derive(Clone, Copy)]
pub(super) struct EqStage {
    band_count: usize,
    preamp: f64,
    release: f32,
    biquads: [Biquad; MAX_BANDS],
    pub(super) generation: u64,
}

impl EqStage {
    pub(super) const FLAT: Self = Self {
        band_count: 0,
        preamp: 1.0,
        release: 1.0,
        biquads: [Biquad::IDENTITY; MAX_BANDS],
        generation: 0,
    };

    pub(super) fn build(eq: Option<&Equalizer>, sample_rate: f64, generation: u64) -> Self {
        let mut s = Self {
            preamp: eq
                .and_then(|e| e.preamp)
                .filter(|p| p.is_finite())
                .map_or(1.0, |db| 10.0_f64.powf(db / 20.0)),
            release: (1.0 - (-1.0 / (LIMITER_RELEASE_SECS * sample_rate.max(1.0))).exp()) as f32,
            generation,
            ..Self::FLAT
        };
        if let Some(eq) = eq {
            for (dst, band) in s.biquads.iter_mut().zip(eq.bands.iter().take(MAX_BANDS)) {
                *dst = Biquad::from_band(band, sample_rate);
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
        let mut v = f64::from(sample) * self.stage.preamp;
        let bands = self.stage.band_count.min(MAX_BANDS);
        for (bq, st) in self
            .stage
            .biquads
            .iter()
            .take(bands)
            .zip(ch_hist.iter_mut().take(bands))
        {
            let [b0, b1, b2, a1, a2] = bq.0;
            let y = b0 * v + st[0];
            st[0] = b1 * v - a1 * y + st[1];
            st[1] = b2 * v - a2 * y;
            v = y;
        }
        v as f32
    }

    fn limit(&mut self, peak: f32) -> f32 {
        let target = if peak > LIMITER_CEILING {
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
        gain: f32,
    ) -> ([f32; MAX_CH], f32) {
        let (mut frame, mut peak) = ([0.0f32; MAX_CH], 0.0f32);
        for (ch, slot) in frame.iter_mut().take(width).enumerate() {
            let s = samples.get(base + ch).copied().unwrap_or(0.0);
            let f = if active { self.filter_sample(s, ch) } else { s };
            *slot = f;
            peak = peak.max(f.abs());
        }
        (frame, (if active { self.limit(peak) } else { 1.0 }) * gain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn band(kind: EqualizerBandType, frequency: f64, gain: f64, q: f64) -> EqualizerBand {
        EqualizerBand {
            kind,
            frequency,
            gain: Some(gain),
            q: Some(q),
        }
    }

    fn run_interleaved(
        dsp: &mut DspState,
        input: &[f32],
        output: &mut [f32],
        channels: usize,
        gain: f32,
    ) {
        let width = channels.clamp(1, MAX_CH);
        let frames = (input.len() / width).min(output.len() / width);
        let active = dsp.is_active();
        for idx in 0..frames {
            let (frame, level) = dsp.process_frame(input, idx * width, width, active, gain);
            for (ch, &val) in frame.iter().take(width).enumerate() {
                if let Some(dst) = output.get_mut(idx * width + ch) {
                    *dst = val * level;
                }
            }
        }
    }

    #[test]
    fn biquad_identity_when_nyquist_or_invalid_sample_rate() {
        let b = band(EqualizerBandType::Peak, 24_000.0, 6.0, 1.0);
        assert_eq!(Biquad::from_band(&b, 48_000.0), Biquad::IDENTITY);
        assert_eq!(Biquad::from_band(&b, 44_100.0), Biquad::IDENTITY);
        assert_eq!(Biquad::from_band(&b, 0.0), Biquad::IDENTITY);
        assert_eq!(Biquad::from_band(&b, -48_000.0), Biquad::IDENTITY);
        assert_eq!(Biquad::from_band(&b, f64::NAN), Biquad::IDENTITY);
    }

    #[test]
    fn biquad_peak_hits_target_gain_at_center_and_flat_away_from_center() {
        let bq = Biquad::from_band(&band(EqualizerBandType::Peak, 1000.0, 6.0, 1.0), 48_000.0);
        assert!((bq.decibels_at(1000.0, 48_000.0) - 6.0).abs() < 0.01);
        assert!(bq.decibels_at(30.0, 48_000.0).abs() < 0.05);
        assert!(bq.decibels_at(18_000.0, 48_000.0).abs() < 0.1);
    }

    #[test]
    fn biquad_low_shelf_boosts_bass_and_leaves_treble_flat() {
        let bq = Biquad::from_band(
            &band(EqualizerBandType::LowShelf, 120.0, 9.0, DEFAULT_Q),
            48_000.0,
        );
        assert!((bq.decibels_at(20.0, 48_000.0) - 9.0).abs() < 0.1);
        assert!((bq.decibels_at(120.0, 48_000.0) - 4.5).abs() < 0.1);
        assert!(bq.decibels_at(10_000.0, 48_000.0).abs() < 0.05);
    }

    #[test]
    fn biquad_high_shelf_cuts_treble_and_leaves_bass_flat() {
        let bq = Biquad::from_band(
            &band(EqualizerBandType::HighShelf, 6000.0, -6.0, DEFAULT_Q),
            48_000.0,
        );
        assert!(bq.decibels_at(50.0, 48_000.0).abs() < 0.05);
        assert!((bq.decibels_at(6000.0, 48_000.0) + 3.0).abs() < 0.25);
        assert!((bq.decibels_at(20_000.0, 48_000.0) + 6.0).abs() < 0.25);
    }

    #[test]
    fn biquad_zero_gain_is_unity_across_spectrum() {
        for kind in [
            EqualizerBandType::Peak,
            EqualizerBandType::LowShelf,
            EqualizerBandType::HighShelf,
        ] {
            let bq = Biquad::from_band(&band(kind, 1000.0, 0.0, 1.0), 48_000.0);
            for freq in [40.0, 1000.0, 12_000.0] {
                assert!(bq.decibels_at(freq, 48_000.0).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn preamp_scales_by_ten_to_db_over_twenty() {
        let eq = Equalizer {
            preamp: Some(-6.0),
            bands: Vec::new(),
        };
        let stage = EqStage::build(Some(&eq), 48_000.0, 1);
        assert!((stage.preamp - 10.0_f64.powf(-6.0 / 20.0)).abs() < 1e-9);
    }

    #[test]
    fn limiter_clamps_peaks_at_ceiling_and_releases_smoothly() {
        let mut dsp = DspState::new();
        dsp.stage = EqStage::build(
            Some(&Equalizer {
                preamp: Some(12.0),
                bands: Vec::new(),
            }),
            48_000.0,
            1,
        );
        let gain_hot = dsp.limit(2.0);
        assert!((gain_hot * 2.0 - LIMITER_CEILING).abs() < 1e-5);
        let after_one = dsp.limit(0.1);
        assert!(after_one > gain_hot && after_one < 1.0);
        for _ in 0..48_000 {
            let _ = dsp.limit(0.1);
        }
        assert!((dsp.envelope - 1.0).abs() < 0.01);
    }

    #[test]
    fn process_frame_applies_preamp_eq_and_limiter_under_ceiling() {
        let mut dsp = DspState::new();
        dsp.stage = EqStage::build(
            Some(&Equalizer {
                preamp: Some(12.0),
                bands: vec![band(EqualizerBandType::Peak, 1000.0, 6.0, 1.0)],
            }),
            48_000.0,
            1,
        );
        let input = [0.8f32; 64];
        let mut output = [0.0f32; 64];
        run_interleaved(&mut dsp, &input, &mut output, 2, 1.0);
        for &s in &output {
            assert!(s.is_finite());
            assert!(
                s.abs() <= LIMITER_CEILING + 1e-4,
                "sample exceeded ceiling: {s}"
            );
        }
    }

    #[test]
    fn process_frame_bypass_scales_by_app_gain_only() {
        let mut dsp = DspState::new();
        let input = [0.5f32, -0.25, 1.0, -1.0];
        let mut output = [0.0f32; 4];
        run_interleaved(&mut dsp, &input, &mut output, 2, 0.5);
        assert_eq!(output, [0.25, -0.125, 0.5, -0.5]);
    }
}
