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
