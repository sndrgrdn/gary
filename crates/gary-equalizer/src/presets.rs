//! Curated equalizer presets, device matching, and AutoEQ / EqualizerAPO text parsing.

use gary_types::{AudioOutputKind, EqualizerBand, EqualizerBandType};
use serde::{Deserialize, Serialize};

/// High-level preset grouping shown in the Equalizer Presets tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PresetCategory {
    General,
    Headphones,
    Speakers,
    Custom,
}

/// A named equalizer preset (built-in or user-imported).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EqPreset {
    pub id: String,
    pub name: String,
    pub category: PresetCategory,
    pub summary: String,
    #[serde(default)]
    pub preamp: f64,
    #[serde(default)]
    pub bands: Vec<EqualizerBand>,
    #[serde(default)]
    pub built_in: bool,
}

const HD6XX_HARMAN_BANDS: [EqualizerBand; 10] = [
    EqualizerBand::new(EqualizerBandType::LowShelf, 105.0, 6.4, 0.7),
    EqualizerBand::new(EqualizerBandType::Peak, 8_800.0, 5.1, 1.42),
    EqualizerBand::new(EqualizerBandType::Peak, 118.0, -3.1, 0.5),
    EqualizerBand::new(EqualizerBandType::Peak, 37.0, 0.7, 3.96),
    EqualizerBand::new(EqualizerBandType::Peak, 3_169.0, -1.7, 3.89),
    EqualizerBand::new(EqualizerBandType::HighShelf, 10_000.0, -2.1, 0.7),
    EqualizerBand::new(EqualizerBandType::Peak, 1_227.0, -1.2, 2.53),
    EqualizerBand::new(EqualizerBandType::Peak, 2_055.0, 1.2, 3.23),
    EqualizerBand::new(EqualizerBandType::Peak, 587.0, 0.4, 1.19),
    EqualizerBand::new(EqualizerBandType::Peak, 5_332.0, -1.1, 5.75),
];

const HD6XX_WORN_PADS_BANDS: [EqualizerBand; 10] = [
    EqualizerBand::new(EqualizerBandType::LowShelf, 105.0, 6.8, 0.70),
    EqualizerBand::new(EqualizerBandType::Peak, 9_243.0, 5.8, 0.21),
    EqualizerBand::new(EqualizerBandType::Peak, 122.0, -3.6, 0.45),
    EqualizerBand::new(EqualizerBandType::Peak, 2_969.0, -4.3, 2.34),
    EqualizerBand::new(EqualizerBandType::Peak, 1_321.0, -3.2, 0.99),
    EqualizerBand::new(EqualizerBandType::HighShelf, 10_000.0, -2.4, 0.70),
    EqualizerBand::new(EqualizerBandType::Peak, 5_093.0, 1.6, 6.00),
    EqualizerBand::new(EqualizerBandType::Peak, 6_455.0, -1.0, 6.00),
    EqualizerBand::new(EqualizerBandType::Peak, 84.0, -0.4, 3.62),
    EqualizerBand::new(EqualizerBandType::Peak, 137.0, 0.3, 2.52),
];

const AIRPODS_MAX_HARMAN_BANDS: [EqualizerBand; 10] = [
    EqualizerBand::new(EqualizerBandType::LowShelf, 105.0, -3.0, 0.7),
    EqualizerBand::new(EqualizerBandType::Peak, 7_273.0, 3.6, 2.41),
    EqualizerBand::new(EqualizerBandType::Peak, 218.0, -2.9, 1.41),
    EqualizerBand::new(EqualizerBandType::Peak, 1_031.0, -3.2, 0.99),
    EqualizerBand::new(EqualizerBandType::Peak, 3_185.0, 3.1, 0.56),
    EqualizerBand::new(EqualizerBandType::HighShelf, 10_000.0, -5.5, 0.7),
    EqualizerBand::new(EqualizerBandType::Peak, 9_508.0, 2.7, 2.2),
    EqualizerBand::new(EqualizerBandType::Peak, 66.0, 0.6, 1.65),
    EqualizerBand::new(EqualizerBandType::Peak, 4_045.0, 2.1, 5.82),
    EqualizerBand::new(EqualizerBandType::Peak, 4_834.0, -1.8, 6.0),
];

const AIRPODS_PRO2_AUTOEQ_BANDS: [EqualizerBand; 10] = [
    EqualizerBand::new(EqualizerBandType::LowShelf, 105.0, 0.5, 0.70),
    EqualizerBand::new(EqualizerBandType::Peak, 427.0, -2.6, 0.80),
    EqualizerBand::new(EqualizerBandType::Peak, 3_647.0, 2.3, 0.77),
    EqualizerBand::new(EqualizerBandType::Peak, 9_516.0, 2.8, 3.44),
    EqualizerBand::new(EqualizerBandType::Peak, 76.0, 1.9, 1.34),
    EqualizerBand::new(EqualizerBandType::HighShelf, 10_000.0, -1.8, 0.70),
    EqualizerBand::new(EqualizerBandType::Peak, 5_938.0, 2.6, 1.27),
    EqualizerBand::new(EqualizerBandType::Peak, 6_486.0, -6.3, 5.92),
    EqualizerBand::new(EqualizerBandType::Peak, 1_172.0, 1.1, 5.05),
    EqualizerBand::new(EqualizerBandType::Peak, 3_326.0, -1.9, 4.40),
];

/// Returns all curated measurement-derived built-in presets in display order.
/// Every preset uses at most 10 bands so Extra Bass and Treble shelves always fit in 16.
#[must_use]
pub fn built_in_presets() -> Vec<EqPreset> {
    let mut hd6xx_optimum = HD6XX_HARMAN_BANDS.to_vec();
    if let Some(low_shelf) = hd6xx_optimum.first_mut() {
        low_shelf.gain = 0.0;
    }
    let mut hd6xx_plus = HD6XX_HARMAN_BANDS.to_vec();
    if let Some(low_shelf) = hd6xx_plus.first_mut() {
        low_shelf.gain = 8.9;
    }

    vec![
        EqPreset {
            id: "off".to_owned(),
            name: "Off".to_owned(),
            category: PresetCategory::General,
            summary: "Unchanged sound".to_owned(),
            preamp: 0.0,
            bands: Vec::new(),
            built_in: true,
        },
        EqPreset {
            id: "hd6xx-harman".to_owned(),
            name: "HD 6XX · Harman".to_owned(),
            category: PresetCategory::Headphones,
            summary: "oratory1990 Harman 2018 over-ear".to_owned(),
            preamp: -6.1,
            bands: HD6XX_HARMAN_BANDS.to_vec(),
            built_in: true,
        },
        EqPreset {
            id: "hd6xx-optimum".to_owned(),
            name: "HD 6XX · HiFi".to_owned(),
            category: PresetCategory::Headphones,
            summary: "oratory1990 neutral bass (Optimum HiFi)".to_owned(),
            preamp: -4.2,
            bands: hd6xx_optimum,
            built_in: true,
        },
        EqPreset {
            id: "hd6xx-harman-plus".to_owned(),
            name: "HD 6XX · Harman+".to_owned(),
            category: PresetCategory::Headphones,
            summary: "oratory1990 Harman with +2.5 dB bass".to_owned(),
            preamp: -8.6,
            bands: hd6xx_plus,
            built_in: true,
        },
        EqPreset {
            id: "hd6xx-worn-pads".to_owned(),
            name: "HD 6XX · Worn".to_owned(),
            category: PresetCategory::Headphones,
            summary: "crinacle GRAS 43AG-7 worn earpads".to_owned(),
            preamp: -6.3,
            bands: HD6XX_WORN_PADS_BANDS.to_vec(),
            built_in: true,
        },
        EqPreset {
            id: "airpods-max-harman".to_owned(),
            name: "AirPods Max".to_owned(),
            category: PresetCategory::Headphones,
            summary: "oratory1990 Harman 2018 over-ear".to_owned(),
            preamp: -4.7,
            bands: AIRPODS_MAX_HARMAN_BANDS.to_vec(),
            built_in: true,
        },
        EqPreset {
            id: "airpods-pro2-autoeq".to_owned(),
            name: "AirPods Pro 2".to_owned(),
            category: PresetCategory::Headphones,
            summary: "crinacle 711 AutoEQ (ANC mode)".to_owned(),
            preamp: -3.3,
            bands: AIRPODS_PRO2_AUTOEQ_BANDS.to_vec(),
            built_in: true,
        },
        EqPreset {
            id: "macbook-balanced".to_owned(),
            name: "MacBook · Ref".to_owned(),
            category: PresetCategory::Speakers,
            summary: "16\" speaker curve (RTINGS / dEQbar)".to_owned(),
            preamp: -2.4,
            bands: vec![
                EqualizerBand::new(EqualizerBandType::HighPass, 38.0, 0.0, 0.71),
                EqualizerBand::new(EqualizerBandType::LowShelf, 88.0, 2.6, 0.71),
                EqualizerBand::new(EqualizerBandType::Peak, 235.0, -1.6, 1.30),
                EqualizerBand::new(EqualizerBandType::Peak, 620.0, -0.8, 1.40),
                EqualizerBand::new(EqualizerBandType::Peak, 1_900.0, 1.1, 1.20),
                EqualizerBand::new(EqualizerBandType::Peak, 3_850.0, 1.3, 1.50),
                EqualizerBand::new(EqualizerBandType::HighShelf, 9_600.0, 1.7, 0.71),
            ],
            built_in: true,
        },
        EqPreset {
            id: "studio-display-flat".to_owned(),
            name: "Studio Display".to_owned(),
            category: PresetCategory::Speakers,
            summary: "10-band near-field boundary correction".to_owned(),
            preamp: -2.5,
            bands: vec![
                EqualizerBand::new(EqualizerBandType::LowShelf, 32.0, 1.0, 1.90),
                EqualizerBand::new(EqualizerBandType::Peak, 64.0, -0.5, 1.40),
                EqualizerBand::new(EqualizerBandType::Peak, 135.0, -4.0, 0.95),
                EqualizerBand::new(EqualizerBandType::Peak, 250.0, -3.5, 0.90),
                EqualizerBand::new(EqualizerBandType::Peak, 500.0, -0.5, 1.15),
                EqualizerBand::new(EqualizerBandType::Peak, 1_000.0, 1.0, 1.00),
                EqualizerBand::new(EqualizerBandType::Peak, 2_000.0, 2.0, 1.00),
                EqualizerBand::new(EqualizerBandType::Peak, 4_000.0, 1.5, 1.00),
                EqualizerBand::new(EqualizerBandType::Peak, 8_000.0, 0.5, 1.40),
                EqualizerBand::new(EqualizerBandType::HighShelf, 16_000.0, -0.5, 1.90),
            ],
            built_in: true,
        },
        EqPreset {
            id: "warm-full".to_owned(),
            name: "Harman Tilt".to_owned(),
            category: PresetCategory::General,
            summary: "Harman / B&K downward house curve".to_owned(),
            preamp: -3.2,
            bands: vec![
                EqualizerBand::new(EqualizerBandType::LowShelf, 105.0, 3.0, 0.71),
                EqualizerBand::new(EqualizerBandType::HighShelf, 6_000.0, -1.8, 0.71),
            ],
            built_in: true,
        },
        EqPreset {
            id: "late-night".to_owned(),
            name: "ISO Loudness".to_owned(),
            category: PresetCategory::General,
            summary: "ISO 226 low-volume equal loudness".to_owned(),
            preamp: -4.2,
            bands: vec![
                EqualizerBand::new(EqualizerBandType::LowShelf, 90.0, 4.0, 0.71),
                EqualizerBand::new(EqualizerBandType::Peak, 3_200.0, -1.5, 1.20),
                EqualizerBand::new(EqualizerBandType::HighShelf, 10_000.0, 1.5, 0.71),
            ],
            built_in: true,
        },
        EqPreset {
            id: "bass-boost".to_owned(),
            name: "Harman Bass +4".to_owned(),
            category: PresetCategory::General,
            summary: "Harman 105 Hz Q 0.71 bass shelf".to_owned(),
            preamp: -4.2,
            bands: vec![EqualizerBand::new(
                EqualizerBandType::LowShelf,
                105.0,
                4.0,
                0.71,
            )],
            built_in: true,
        },
    ]
}

/// Returns the best matching built-in preset ID for an output device class.
#[must_use]
pub const fn suggested_preset_for_output(kind: AudioOutputKind) -> Option<&'static str> {
    match kind {
        AudioOutputKind::SennheiserHd6xx | AudioOutputKind::WiredHeadphones => Some("hd6xx-harman"),
        AudioOutputKind::AirPodsMax => Some("airpods-max-harman"),
        AudioOutputKind::AirPodsPro => Some("airpods-pro2-autoeq"),
        AudioOutputKind::MacBookSpeakers => Some("macbook-balanced"),
        AudioOutputKind::StudioDisplay => Some("studio-display-flat"),
        AudioOutputKind::BluetoothHeadphones | AudioOutputKind::ExternalOutput => None,
    }
}

/// Returns whether `preset` belongs in the smart preset list for `kind`.
#[must_use]
pub fn preset_matches_output(preset: &EqPreset, kind: AudioOutputKind) -> bool {
    if !preset.built_in || preset.id == "off" || preset.category == PresetCategory::General {
        return true;
    }
    match preset.id.as_str() {
        "hd6xx-harman" | "hd6xx-optimum" | "hd6xx-harman-plus" | "hd6xx-worn-pads" => matches!(
            kind,
            AudioOutputKind::SennheiserHd6xx | AudioOutputKind::WiredHeadphones
        ),
        "airpods-max-harman" => matches!(kind, AudioOutputKind::AirPodsMax),
        "airpods-pro2-autoeq" => matches!(kind, AudioOutputKind::AirPodsPro),
        "macbook-balanced" => matches!(kind, AudioOutputKind::MacBookSpeakers),
        "studio-display-flat" => matches!(kind, AudioOutputKind::StudioDisplay),
        _ => true,
    }
}

/// Parses an EqualizerAPO / AutoEQ `ParametricEQ.txt` block into `(preamp_db, bands)`.
pub fn parse_apo_text(raw: &str) -> Result<(f64, Vec<EqualizerBand>), String> {
    let mut preamp = 0.0_f64;
    let mut bands = Vec::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("preamp:") {
            let token = rest
                .split_whitespace()
                .next()
                .ok_or_else(|| "missing preamp value".to_owned())?;
            let val: f64 = token
                .parse()
                .map_err(|_| format!("invalid preamp value \"{token}\""))?;
            if !val.is_finite() {
                return Err("preamp value must be finite".to_owned());
            }
            preamp = val.clamp(EqualizerBand::MIN_GAIN_DB, EqualizerBand::MAX_GAIN_DB);
            continue;
        }
        if !lower.starts_with("filter ") {
            continue;
        }
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let Some(pos_colon) = tokens.iter().position(|t| t.ends_with(':')) else {
            continue;
        };
        let rest = &tokens[pos_colon + 1..];
        if rest.len() < 4 {
            return Err(format!("incomplete filter line: \"{trimmed}\""));
        }
        let enabled = match rest[0].to_ascii_uppercase().as_str() {
            "ON" => true,
            "OFF" => false,
            other => {
                return Err(format!(
                    "expected ON or OFF in filter line, got \"{other}\""
                ));
            }
        };
        let kind = EqualizerBandType::parse(rest[1])
            .ok_or_else(|| format!("unsupported filter type \"{}\"", rest[1]))?;
        let mut freq = None;
        let mut gain = 0.0_f64;
        let mut q = EqualizerBand::default_q();
        let mut i = 2usize;
        while i < rest.len() {
            match rest[i].to_ascii_lowercase().as_str() {
                "fc" if i + 1 < rest.len() => {
                    let v: f64 = rest[i + 1]
                        .parse()
                        .map_err(|_| format!("invalid frequency \"{}\"", rest[i + 1]))?;
                    freq = Some(v);
                    i += 2;
                }
                "gain" if i + 1 < rest.len() => {
                    let v: f64 = rest[i + 1]
                        .parse()
                        .map_err(|_| format!("invalid gain \"{}\"", rest[i + 1]))?;
                    gain = v;
                    i += 2;
                }
                "q" if i + 1 < rest.len() => {
                    let v: f64 = rest[i + 1]
                        .parse()
                        .map_err(|_| format!("invalid Q \"{}\"", rest[i + 1]))?;
                    q = v;
                    i += 2;
                }
                _ => i += 1,
            }
        }
        let frequency = freq.ok_or_else(|| format!("missing Fc in filter line: \"{trimmed}\""))?;
        let band = EqualizerBand {
            kind,
            frequency,
            gain,
            q,
            enabled,
        };
        band.validate()?;
        if bands.len() < gary_types::Equalizer::MAX_BANDS {
            bands.push(band);
        } else {
            return Err(format!(
                "AutoEQ text has more than {} filters",
                gary_types::Equalizer::MAX_BANDS
            ));
        }
    }

    if bands.is_empty() {
        return Err("no AutoEQ / EqualizerAPO Filter lines found".to_owned());
    }
    Ok((preamp, bands))
}

/// Formats `(preamp_db, bands)` into standard EqualizerAPO / AutoEQ text format.
#[must_use]
pub fn format_apo_text(preamp: f64, bands: &[EqualizerBand]) -> String {
    let mut out = format!("Preamp: {preamp:.1} dB\n");
    for (idx, band) in bands.iter().enumerate() {
        let on_off = if band.enabled { "ON" } else { "OFF" };
        let kind = match band.kind {
            EqualizerBandType::Peak => "PK",
            EqualizerBandType::LowShelf => "LSC",
            EqualizerBandType::HighShelf => "HSC",
            EqualizerBandType::LowPass => "LPQ",
            EqualizerBandType::HighPass => "HPQ",
        };
        let line = match band.kind {
            EqualizerBandType::LowPass | EqualizerBandType::HighPass => format!(
                "Filter {}: {on_off} {kind} Fc {:.0} Hz Q {:.2}\n",
                idx + 1,
                band.frequency,
                band.q
            ),
            EqualizerBandType::Peak
            | EqualizerBandType::LowShelf
            | EqualizerBandType::HighShelf => format!(
                "Filter {}: {on_off} {kind} Fc {:.0} Hz Gain {:.1} dB Q {:.2}\n",
                idx + 1,
                band.frequency,
                band.gain,
                band.q
            ),
        };
        out.push_str(&line);
    }
    out
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::{
        AudioOutputKind, built_in_presets, format_apo_text, parse_apo_text, preset_matches_output,
        suggested_preset_for_output,
    };

    #[tear_pbt::test]
    fn built_in_presets_are_valid_and_fit_with_shelves() {
        property(gens::constant(()), |_cx, ()| {
            let presets = built_in_presets();
            prop_assert!(presets.len() >= 8);
            for preset in &presets {
                prop_assert!(preset.bands.len() <= gary_types::Equalizer::MAX_BANDS - 2);
                prop_assert!(preset.preamp.is_finite());
                for band in &preset.bands {
                    prop_assert!(band.validate().is_ok());
                }
                if !preset.bands.is_empty() {
                    let text = format_apo_text(preset.preamp, &preset.bands);
                    let (preamp, parsed) = parse_apo_text(&text).expect("APO round-trip");
                    prop_assert!((preamp - preset.preamp).abs() <= 0.15);
                    prop_assert_eq!(parsed.len(), preset.bands.len());
                }
            }
            let hd6xx = AudioOutputKind::classify("Sennheiser HD 6XX", "usb");
            let ext_hp = AudioOutputKind::classify("External Headphones", "builtin");
            let ap_max = AudioOutputKind::classify("Sander’s AirPods Max", "bluetooth");
            let ap_pro = AudioOutputKind::classify("AirPods Pro", "bluetooth");
            let mbp = AudioOutputKind::classify("MacBook Pro Speakers", "builtin");
            let sd = AudioOutputKind::classify("Studio Display XDR", "usb");
            prop_assert_eq!(presets.len(), 12);
            prop_assert_eq!(hd6xx, AudioOutputKind::SennheiserHd6xx);
            prop_assert_eq!(ext_hp, AudioOutputKind::WiredHeadphones);
            prop_assert_eq!(ap_max, AudioOutputKind::AirPodsMax);
            prop_assert_eq!(ap_pro, AudioOutputKind::AirPodsPro);
            prop_assert_eq!(mbp, AudioOutputKind::MacBookSpeakers);
            prop_assert_eq!(sd, AudioOutputKind::StudioDisplay);

            prop_assert_eq!(suggested_preset_for_output(hd6xx), Some("hd6xx-harman"));
            prop_assert_eq!(suggested_preset_for_output(ext_hp), Some("hd6xx-harman"));
            prop_assert_eq!(
                suggested_preset_for_output(ap_max),
                Some("airpods-max-harman")
            );
            prop_assert_eq!(
                suggested_preset_for_output(ap_pro),
                Some("airpods-pro2-autoeq")
            );
            prop_assert_eq!(suggested_preset_for_output(mbp), Some("macbook-balanced"));
            prop_assert_eq!(suggested_preset_for_output(sd), Some("studio-display-flat"));

            let mbp_ids: Vec<&str> = presets
                .iter()
                .filter(|p| preset_matches_output(p, mbp))
                .map(|p| p.id.as_str())
                .collect();
            prop_assert!(mbp_ids.contains(&"macbook-balanced"));
            prop_assert!(!mbp_ids.contains(&"hd6xx-harman"));
            prop_assert!(!mbp_ids.contains(&"airpods-max-harman"));
            prop_assert!(!mbp_ids.contains(&"airpods-pro2-autoeq"));
            prop_assert!(!mbp_ids.contains(&"studio-display-flat"));
            prop_assert!(parse_apo_text("hello world").is_err());
        })
        .check();
    }
}
