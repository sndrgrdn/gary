//! Pure RBJ biquad frequency response math, auto-preamp, and log-axis mapping.

use gary_types::{BiquadCoeffs, Equalizer, EqualizerBand};

/// Standard 10-band ISO center frequencies (Hz) for graphic EQ mode.
pub const GRAPHIC_FREQS: [f64; 10] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0,
];

/// Display labels corresponding to [`GRAPHIC_FREQS`].
pub const GRAPHIC_LABELS: [&str; 10] = [
    "31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
];

/// Default Q factor for 10-band ISO octave graphic EQ peaking filters.
pub const GRAPHIC_Q: f64 = 1.414;

/// Visible frequency axis lower bound (Hz).
pub const AXIS_MIN_FREQ: f64 = 20.0;
/// Visible frequency axis upper bound (Hz).
pub const AXIS_MAX_FREQ: f64 = 20_000.0;
/// Visible gain axis bound (+/- dB).
pub const AXIS_GAIN_SPAN_DB: f64 = 15.0;
/// Reference sample rate for preview curves when no live device rate is known.
pub const PREVIEW_SAMPLE_RATE: f64 = 48_000.0;

/// Samples log-spaced `(freq_hz, db)` points from 20 Hz to 20 kHz.
#[must_use]
pub fn sample_curve(eq: Option<&Equalizer>, sample_rate: f64, points: usize) -> Vec<(f64, f64)> {
    let count = points.max(2);
    let log_min = AXIS_MIN_FREQ.ln();
    let log_span = AXIS_MAX_FREQ.ln() - log_min;
    let coeffs: Vec<BiquadCoeffs> = eq.map_or_else(Vec::new, |spec| {
        spec.bands
            .iter()
            .take(Equalizer::MAX_BANDS)
            .map(|b| BiquadCoeffs::from_band(b, sample_rate))
            .collect()
    });
    let preamp = eq
        .map(|s| s.preamp)
        .filter(|p| p.is_finite())
        .unwrap_or(0.0);
    (0..count)
        .map(|i| {
            let t = i as f64 / (count - 1) as f64;
            let freq = (log_min + log_span * t).exp();
            let mut db = preamp;
            for c in &coeffs {
                db += c.magnitude_db(freq, sample_rate);
            }
            (freq, db)
        })
        .collect()
}

/// Computes negative preamp headroom (dB) needed so the maximum summed boost sits at 0 dB.
#[must_use]
pub fn compute_auto_preamp(bands: &[EqualizerBand]) -> f64 {
    let temp = Equalizer {
        preamp: 0.0,
        bands: bands.iter().take(Equalizer::MAX_BANDS).copied().collect(),
    };
    let max_boost = sample_curve(Some(&temp), PREVIEW_SAMPLE_RATE, 128)
        .into_iter()
        .map(|(_, db)| db)
        .fold(0.0_f64, f64::max);
    let raw = -(max_boost.max(0.0));
    ((raw * 10.0).floor() / 10.0).clamp(EqualizerBand::MIN_GAIN_DB, 0.0)
}

/// Maps a frequency (Hz) logarithmically onto normalized `[0.0, 1.0]` X coordinates.
#[must_use]
pub fn freq_to_norm(freq_hz: f64) -> f32 {
    if !freq_hz.is_finite() {
        return 0.5;
    }
    let clamped = freq_hz.clamp(AXIS_MIN_FREQ, AXIS_MAX_FREQ);
    let t = (clamped.ln() - AXIS_MIN_FREQ.ln()) / (AXIS_MAX_FREQ.ln() - AXIS_MIN_FREQ.ln());
    t.clamp(0.0, 1.0) as f32
}

/// Maps a normalized `[0.0, 1.0]` X coordinate back to a logarithmic frequency (Hz).
#[must_use]
pub fn norm_to_freq(t: f32) -> f64 {
    let u = if t.is_finite() {
        f64::from(t.clamp(0.0, 1.0))
    } else {
        0.5
    };
    let hz = (AXIS_MIN_FREQ.ln() + (AXIS_MAX_FREQ.ln() - AXIS_MIN_FREQ.ln()) * u).exp();
    hz.round().clamp(AXIS_MIN_FREQ, AXIS_MAX_FREQ)
}

/// Maps a gain (dB) onto normalized `[0.0, 1.0]` Y coordinates (top = `+span`, bottom = `-span`).
#[must_use]
pub fn gain_to_norm(gain_db: f64) -> f32 {
    if !gain_db.is_finite() {
        return 0.5;
    }
    let norm = 0.5 - (gain_db / (AXIS_GAIN_SPAN_DB * 2.0));
    norm.clamp(0.0, 1.0) as f32
}

/// Maps a normalized `[0.0, 1.0]` Y coordinate back to a gain (dB), rounded to 0.1 dB.
#[must_use]
pub fn norm_to_gain(t: f32) -> f64 {
    let u = if t.is_finite() {
        f64::from(t.clamp(0.0, 1.0))
    } else {
        0.5
    };
    let db = (0.5 - u) * (AXIS_GAIN_SPAN_DB * 2.0);
    ((db * 10.0).round() / 10.0).clamp(EqualizerBand::MIN_GAIN_DB, EqualizerBand::MAX_GAIN_DB)
}

/// Formats a frequency compactly (for example `"105 Hz"` or `"3.2 kHz"`).
#[must_use]
pub fn format_freq(freq_hz: f64) -> String {
    if freq_hz >= 1_000.0 {
        let khz = freq_hz / 1_000.0;
        if (khz - khz.round()).abs() < 0.05 {
            format!("{:.0} kHz", khz.round())
        } else {
            format!("{khz:.1} kHz")
        }
    } else {
        format!("{:.0} Hz", freq_hz.round())
    }
}

/// Formats a signed dB value compactly (for example `"+2.5 dB"`, `"-0.8 dB"`, or `"0.0 dB"`).
#[must_use]
pub fn format_db(db: f64) -> String {
    if !db.is_finite() || db.abs() < 0.05 {
        "0.0 dB".to_owned()
    } else if db > 0.0 {
        format!("+{db:.1} dB")
    } else {
        format!("{db:.1} dB")
    }
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::{
        AXIS_GAIN_SPAN_DB, AXIS_MAX_FREQ, AXIS_MIN_FREQ, compute_auto_preamp, freq_to_norm,
        gain_to_norm, norm_to_freq, norm_to_gain, sample_curve,
    };
    use gary_types::{EqualizerBand, EqualizerBandType};

    #[tear_pbt::test]
    fn axis_round_trips_and_auto_preamp_tames_boosts() {
        property(
            gens::tuple((
                gens::u16_range(20..=20_000).map(f64::from),
                gens::i8_range(-15..=15).map(f64::from),
            )),
            |_cx, (freq, gain)| {
                let f2 = norm_to_freq(freq_to_norm(freq));
                let rel_err = ((f2 - freq) / freq).abs();
                prop_assert!(
                    (AXIS_MIN_FREQ..=AXIS_MAX_FREQ).contains(&f2) && rel_err < 0.02,
                    "freq round-trip {freq} -> {f2}"
                );
                let g2 = norm_to_gain(gain_to_norm(gain));
                prop_assert!(
                    (g2 - gain).abs() <= 0.15 && g2.abs() <= AXIS_GAIN_SPAN_DB + 0.1,
                    "gain round-trip {gain} -> {g2}"
                );
                let bands = [EqualizerBand::new(EqualizerBandType::Peak, freq, gain, 1.0)];
                let preamp = compute_auto_preamp(&bands);
                prop_assert!((EqualizerBand::MIN_GAIN_DB..=0.0).contains(&preamp));
                let curve = sample_curve(None, 48_000.0, 32);
                prop_assert_eq!(curve.len(), 32);
                prop_assert!(curve.iter().all(|(_, db)| db.abs() < 1e-9));
            },
        )
        .check();
    }
}
