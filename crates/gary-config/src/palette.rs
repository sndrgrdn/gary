//! `palette.toml` color palette compatible with Omarchy `colors.toml`.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

use gary_types::{ColorError, Rgba, is_valid_color_token};

/// Error parsing `palette.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteError {
    InvalidToml(String),
    InvalidKey(String),
    NonStringValue(String),
    InvalidColor { key: String, error: ColorError },
}

impl fmt::Display for PaletteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidToml(msg) => write!(f, "invalid palette.toml: {msg}"),
            Self::InvalidKey(key) => {
                write!(f, "palette key \"{key}\" is not a valid color token name")
            }
            Self::NonStringValue(key) => {
                write!(f, "palette key \"{key}\" must be a hex color string")
            }
            Self::InvalidColor { key, error } => {
                write!(f, "palette key \"{key}\": {error}")
            }
        }
    }
}

impl Error for PaletteError {}

/// Named sRGB color tokens loaded from `palette.toml`.
#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    colors: BTreeMap<String, Rgba>,
}

impl Default for Palette {
    fn default() -> Self {
        Self::builtin_dark()
    }
}

impl Palette {
    /// Built-in default dark palette used when `palette.toml` is absent.
    #[must_use]
    pub fn builtin_dark() -> Self {
        let entries = [
            ("background", Rgba::from_u8(0x16, 0x16, 0x1e, 0xff)),
            ("foreground", Rgba::from_u8(0xe5, 0xe9, 0xf0, 0xff)),
            ("accent", Rgba::from_u8(0x7a, 0xa2, 0xf7, 0xff)),
            ("good", Rgba::from_u8(0x9e, 0xce, 0x6a, 0xff)),
            ("warn", Rgba::from_u8(0xe0, 0xaf, 0x68, 0xff)),
            ("bad", Rgba::from_u8(0xf7, 0x76, 0x8e, 0xff)),
            ("muted", Rgba::from_u8(0x56, 0x5f, 0x89, 0xff)),
            ("surface", Rgba::from_u8(0x1f, 0x23, 0x35, 0xff)),
        ];
        Self {
            colors: entries
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect(),
        }
    }

    /// Parses a TOML table of `token = "#rrggbb[aa]"` entries overlaid on the built-in defaults.
    pub fn parse_toml(raw: &str) -> Result<Self, PaletteError> {
        Self::parse_toml_with_keys(raw).map(|(palette, _)| palette)
    }

    /// Parses a TOML palette and also returns the set of color token names explicitly present in
    /// `raw` (excluding the `mode` key).
    pub fn parse_toml_with_keys(raw: &str) -> Result<(Self, BTreeSet<String>), PaletteError> {
        let table: toml::Table =
            toml::from_str(raw).map_err(|e| PaletteError::InvalidToml(e.to_string()))?;
        let mut colors = Self::builtin_dark().colors;
        let mut explicit_keys = BTreeSet::new();
        for (key, value) in table {
            if key == "mode" {
                if matches!(value.as_str(), Some("dark" | "light")) {
                    continue;
                }
                return Err(PaletteError::NonStringValue(key));
            }
            if !is_valid_color_token(&key) {
                return Err(PaletteError::InvalidKey(key));
            }
            let Some(s) = value.as_str() else {
                return Err(PaletteError::NonStringValue(key));
            };
            let rgba = Rgba::parse_hex(s).map_err(|error| PaletteError::InvalidColor {
                key: key.clone(),
                error,
            })?;
            explicit_keys.insert(key.clone());
            colors.insert(key, rgba);
        }
        Ok((Self { colors }, explicit_keys))
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<Rgba> {
        self.colors.get(name).copied()
    }

    #[must_use]
    pub fn colors(&self) -> &BTreeMap<String, Rgba> {
        &self.colors
    }
}
