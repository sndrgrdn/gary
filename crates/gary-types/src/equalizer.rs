//! Shared parametric equalizer DTOs and RBJ Audio EQ Cookbook biquad math.

use serde::{Deserialize, Serialize};

/// Supported RBJ biquad filter types for system-wide audio equalization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EqualizerBandType {
    Peak,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
}

impl EqualizerBandType {
    pub const ALL: [Self; 5] = [
        Self::Peak,
        Self::LowShelf,
        Self::HighShelf,
        Self::HighPass,
        Self::LowPass,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Peak => "peak",
            Self::LowShelf => "lowShelf",
            Self::HighShelf => "highShelf",
            Self::LowPass => "lowPass",
            Self::HighPass => "highPass",
        }
    }

    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Peak => "PK",
            Self::LowShelf => "LS",
            Self::HighShelf => "HS",
            Self::LowPass => "LP",
            Self::HighPass => "HP",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "peak" | "pk" | "peq" => Some(Self::Peak),
            "lowshelf" | "low_shelf" | "low-shelf" | "ls" | "lsc" => Some(Self::LowShelf),
            "highshelf" | "high_shelf" | "high-shelf" | "hs" | "hsc" => Some(Self::HighShelf),
            "lowpass" | "low_pass" | "low-pass" | "lp" | "lpq" => Some(Self::LowPass),
            "highpass" | "high_pass" | "high-pass" | "hp" | "hpq" => Some(Self::HighPass),
            _ => None,
        }
    }
}

const fn default_true() -> bool {
    true
}

/// One parametric filter band in an [`Equalizer`] chain.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqualizerBand {
    #[serde(rename = "type")]
    pub kind: EqualizerBandType,
    pub frequency: f64,
    #[serde(default)]
    pub gain: f64,
    #[serde(default = "EqualizerBand::default_q")]
    pub q: f64,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl EqualizerBand {
    pub const MIN_FREQ_HZ: f64 = 20.0;
    pub const MAX_FREQ_HZ: f64 = 20_000.0;
    pub const MIN_GAIN_DB: f64 = -24.0;
    pub const MAX_GAIN_DB: f64 = 24.0;
    pub const MIN_Q: f64 = 0.1;
    pub const MAX_Q: f64 = 18.0;

    #[must_use]
    pub const fn default_q() -> f64 {
        0.707
    }

    #[must_use]
    pub const fn new(kind: EqualizerBandType, frequency: f64, gain: f64, q: f64) -> Self {
        Self {
            kind,
            frequency,
            gain,
            q,
            enabled: true,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if !self.frequency.is_finite()
            || !(Self::MIN_FREQ_HZ..=Self::MAX_FREQ_HZ).contains(&self.frequency)
        {
            return Err("band frequency must be between 20 and 20000 Hz".to_owned());
        }
        if !self.gain.is_finite() || !(Self::MIN_GAIN_DB..=Self::MAX_GAIN_DB).contains(&self.gain) {
            return Err("band gain must be between -24 and 24 dB".to_owned());
        }
        if !self.q.is_finite() || !(Self::MIN_Q..=Self::MAX_Q).contains(&self.q) {
            return Err("band Q must be between 0.1 and 18".to_owned());
        }
        Ok(())
    }
}

/// System-wide parametric equalizer configuration applied by the CoreAudio process tap.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Equalizer {
    #[serde(default)]
    pub preamp: f64,
    #[serde(default)]
    pub bands: Vec<EqualizerBand>,
}

impl Equalizer {
    pub const MAX_BANDS: usize = 16;

    pub fn validate(&self) -> Result<(), String> {
        if !self.preamp.is_finite()
            || !(EqualizerBand::MIN_GAIN_DB..=EqualizerBand::MAX_GAIN_DB).contains(&self.preamp)
        {
            return Err("preamp must be between -24 and 24 dB".to_owned());
        }
        if self.bands.len() > Self::MAX_BANDS {
            return Err(format!(
                "equalizer supports at most {} bands",
                Self::MAX_BANDS
            ));
        }
        for band in &self.bands {
            band.validate()?;
        }
        Ok(())
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        let preamp_active = self.preamp.is_finite() && self.preamp.abs() > 1e-6;
        let band_active = self.bands.iter().any(|b| {
            b.enabled
                && match b.kind {
                    EqualizerBandType::LowPass | EqualizerBandType::HighPass => true,
                    EqualizerBandType::Peak
                    | EqualizerBandType::LowShelf
                    | EqualizerBandType::HighShelf => b.gain.is_finite() && b.gain.abs() > 1e-6,
                }
        });
        preamp_active || band_active
    }
}

/// Lightweight equalizer status published on [`AudioSnapshot`](crate::AudioSnapshot) for Menu Bar Panels.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqualizerSummary {
    pub preset_id: String,
    pub preset_name: String,
    pub active: bool,
    pub bypassed: bool,
    pub problem: Option<String>,
}

/// Compact quick-select equalizer preset shown in the `gary.audio` menu bar panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuickEqPreset {
    pub id: &'static str,
    pub label: &'static str,
}

/// Broad audio output device class used to choose smart default and quick equalizer presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AudioOutputKind {
    MacBookSpeakers,
    StudioDisplay,
    SennheiserHd6xx,
    WiredHeadphones,
    AirPodsMax,
    AirPodsPro,
    BluetoothHeadphones,
    ExternalOutput,
}

impl AudioOutputKind {
    /// Classifies an audio output endpoint from its display name and CoreAudio transport label.
    #[must_use]
    pub fn classify(name: &str, transport: &str) -> Self {
        let lower = name.to_ascii_lowercase();
        let is_bt = transport.eq_ignore_ascii_case("bluetooth");
        if ["hd 6xx", "hd6xx", "hd 650", "hd650", "sennheiser"]
            .iter()
            .any(|needle| lower.contains(needle))
        {
            return Self::SennheiserHd6xx;
        }
        if lower.contains("airpods max") {
            return Self::AirPodsMax;
        }
        if lower.contains("airpods pro") {
            return Self::AirPodsPro;
        }
        if lower.contains("studio display") {
            return Self::StudioDisplay;
        }
        if !is_bt
            && [
                "headphone",
                "dac",
                "amp",
                "schiit",
                "fiio",
                "topping",
                "qudelix",
                "dragonfly",
                "dongle",
                "motu",
                "scarlett",
                "focusrite",
                "interface",
            ]
            .iter()
            .any(|needle| lower.contains(needle))
        {
            return Self::WiredHeadphones;
        }
        if lower.contains("macbook")
            || (transport.eq_ignore_ascii_case("builtin") && lower.contains("speaker"))
        {
            return Self::MacBookSpeakers;
        }
        let is_bt_speaker = [
            "speaker", "soundbar", "homepod", "sonos", "jbl", "boom", "marshall",
        ]
        .iter()
        .any(|needle| lower.contains(needle));
        if [
            "airpods", "earbud", "beats", "bose", "sony", "wh-", "wf-", "qc",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
            || (is_bt && !is_bt_speaker)
        {
            return Self::BluetoothHeadphones;
        }
        Self::ExternalOutput
    }

    /// Returns the four quick-select presets tailored for this output class.
    #[must_use]
    pub const fn quick_presets(self) -> [QuickEqPreset; 4] {
        match self {
            Self::SennheiserHd6xx | Self::WiredHeadphones => [
                QuickEqPreset {
                    id: "off",
                    label: "Off",
                },
                QuickEqPreset {
                    id: "hd6xx-harman",
                    label: "Harman",
                },
                QuickEqPreset {
                    id: "hd6xx-optimum",
                    label: "HiFi",
                },
                QuickEqPreset {
                    id: "hd6xx-harman-plus",
                    label: "Harman+",
                },
            ],
            Self::AirPodsMax => [
                QuickEqPreset {
                    id: "off",
                    label: "Off",
                },
                QuickEqPreset {
                    id: "airpods-max-harman",
                    label: "Harman",
                },
                QuickEqPreset {
                    id: "warm-full",
                    label: "Tilt",
                },
                QuickEqPreset {
                    id: "late-night",
                    label: "Loud",
                },
            ],
            Self::AirPodsPro => [
                QuickEqPreset {
                    id: "off",
                    label: "Off",
                },
                QuickEqPreset {
                    id: "airpods-pro2-autoeq",
                    label: "AutoEQ",
                },
                QuickEqPreset {
                    id: "warm-full",
                    label: "Tilt",
                },
                QuickEqPreset {
                    id: "late-night",
                    label: "Loud",
                },
            ],
            Self::MacBookSpeakers => [
                QuickEqPreset {
                    id: "off",
                    label: "Off",
                },
                QuickEqPreset {
                    id: "macbook-balanced",
                    label: "Ref",
                },
                QuickEqPreset {
                    id: "warm-full",
                    label: "Tilt",
                },
                QuickEqPreset {
                    id: "late-night",
                    label: "Loud",
                },
            ],
            Self::StudioDisplay => [
                QuickEqPreset {
                    id: "off",
                    label: "Off",
                },
                QuickEqPreset {
                    id: "studio-display-flat",
                    label: "Flat",
                },
                QuickEqPreset {
                    id: "warm-full",
                    label: "Tilt",
                },
                QuickEqPreset {
                    id: "late-night",
                    label: "Loud",
                },
            ],
            Self::BluetoothHeadphones | Self::ExternalOutput => [
                QuickEqPreset {
                    id: "off",
                    label: "Off",
                },
                QuickEqPreset {
                    id: "warm-full",
                    label: "Tilt",
                },
                QuickEqPreset {
                    id: "bass-boost",
                    label: "Bass+",
                },
                QuickEqPreset {
                    id: "late-night",
                    label: "Loud",
                },
            ],
        }
    }

    /// Returns a human-readable label for preset section headings.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::MacBookSpeakers => "MacBook speakers",
            Self::StudioDisplay => "Studio Display",
            Self::SennheiserHd6xx => "Sennheiser HD 6XX",
            Self::WiredHeadphones => "headphones / DAC",
            Self::AirPodsMax => "AirPods Max",
            Self::AirPodsPro => "AirPods Pro",
            Self::BluetoothHeadphones => "Bluetooth headphones",
            Self::ExternalOutput => "this output",
        }
    }
}

/// Normalized RBJ Audio EQ Cookbook biquad coefficients `[b0, b1, b2, a1, a2]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiquadCoeffs(pub [f64; 5]);

impl BiquadCoeffs {
    pub const IDENTITY: Self = Self([1.0, 0.0, 0.0, 0.0, 0.0]);

    /// Computes normalized biquad coefficients for `band` at `sample_rate` Hz.
    #[must_use]
    pub fn from_band(band: &EqualizerBand, sample_rate: f64) -> Self {
        if !band.enabled {
            return Self::IDENTITY;
        }
        let nyq = sample_rate * 0.5;
        if !sample_rate.is_finite()
            || nyq <= 0.0
            || !band.frequency.is_finite()
            || band.frequency <= 0.0
            || band.frequency >= nyq
        {
            return Self::IDENTITY;
        }
        let gain = if band.gain.is_finite() {
            band.gain
                .clamp(EqualizerBand::MIN_GAIN_DB, EqualizerBand::MAX_GAIN_DB)
        } else {
            0.0
        };
        let q = if band.q.is_finite() && band.q > 0.0 {
            band.q.clamp(EqualizerBand::MIN_Q, EqualizerBand::MAX_Q)
        } else {
            EqualizerBand::default_q()
        };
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
            EqualizerBandType::LowPass => (
                [(1.0 - cw) * 0.5, 1.0 - cw, (1.0 - cw) * 0.5],
                [1.0 + al, -2.0 * cw, 1.0 - al],
            ),
            EqualizerBandType::HighPass => (
                [(1.0 + cw) * 0.5, -(1.0 + cw), (1.0 + cw) * 0.5],
                [1.0 + al, -2.0 * cw, 1.0 - al],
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

    /// Evaluates the magnitude response in dB at `freq_hz` for `sample_rate` Hz.
    #[must_use]
    pub fn magnitude_db(self, freq_hz: f64, sample_rate: f64) -> f64 {
        let [b0, b1, b2, a1, a2] = self.0;
        let w = 2.0 * std::f64::consts::PI * freq_hz / sample_rate;
        let (c1, s1) = (w.cos(), w.sin());
        let (c2, s2) = ((2.0 * w).cos(), (2.0 * w).sin());
        let num = (b0 + b1 * c1 + b2 * c2).hypot(b1 * s1 + b2 * s2);
        let den = (1.0 + a1 * c1 + a2 * c2).hypot(a1 * s1 + a2 * s2);
        if !num.is_finite() || !den.is_finite() || den <= 0.0 {
            return 0.0;
        }
        20.0 * (num / den).max(1e-12).log10()
    }
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::AudioOutputKind;

    #[tear_pbt::test]
    fn classifies_audio_outputs_accurately() {
        property(gens::constant(()), |_cx, ()| {
            prop_assert_eq!(
                AudioOutputKind::classify("MacBook Pro Speakers", "builtin"),
                AudioOutputKind::MacBookSpeakers
            );
            prop_assert_eq!(
                AudioOutputKind::classify("External Headphones", "builtin"),
                AudioOutputKind::WiredHeadphones
            );
            prop_assert_eq!(
                AudioOutputKind::classify("Sennheiser HD 6XX", "usb"),
                AudioOutputKind::SennheiserHd6xx
            );
            prop_assert_eq!(
                AudioOutputKind::classify("Topping DX3 Pro+ DAC", "usb"),
                AudioOutputKind::WiredHeadphones
            );
            prop_assert_eq!(
                AudioOutputKind::classify("Sander’s AirPods Max", "bluetooth"),
                AudioOutputKind::AirPodsMax
            );
            prop_assert_eq!(
                AudioOutputKind::classify("AirPods Pro", "bluetooth"),
                AudioOutputKind::AirPodsPro
            );
            prop_assert_eq!(
                AudioOutputKind::classify("Studio Display XDR", "usb"),
                AudioOutputKind::StudioDisplay
            );
            prop_assert_eq!(
                AudioOutputKind::classify("Beats Studio", "bluetooth"),
                AudioOutputKind::BluetoothHeadphones
            );
            prop_assert_eq!(
                AudioOutputKind::classify("JBL Flip 6", "bluetooth"),
                AudioOutputKind::ExternalOutput
            );
            prop_assert_eq!(
                AudioOutputKind::classify("LG UltraFine", "hdmi"),
                AudioOutputKind::ExternalOutput
            );
        })
        .check();
    }
}
