//! Theme color palette (`palette.toml`).

use std::collections::BTreeMap;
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
        Self::dark()
    }
}

impl Palette {
    /// Compiled-in Carbon Glass dark palette.
    #[must_use]
    pub fn dark() -> Self {
        let entries = [
            ("background", Rgba::from_u8(0x0a, 0x0a, 0x0a, 0xff)),
            ("foreground", Rgba::from_u8(0xed, 0xec, 0xe7, 0xff)),
            ("accent", Rgba::from_u8(0xdc, 0x1f, 0x3a, 0xff)),
            ("good", Rgba::from_u8(0x8a, 0x9a, 0x7b, 0xff)),
            ("warn", Rgba::from_u8(0xc4, 0xb2, 0x8a, 0xff)),
            ("bad", Rgba::from_u8(0xff, 0x40, 0x57, 0xff)),
            ("muted", Rgba::from_u8(0x68, 0x68, 0x68, 0xff)),
            ("surface", Rgba::from_u8(0x1c, 0x1c, 0x1c, 0xff)),
        ];
        Self {
            colors: entries
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect(),
        }
    }

    /// Compiled-in Carbon Glass light companion palette.
    #[must_use]
    pub fn light() -> Self {
        let entries = [
            ("background", Rgba::from_u8(0xf5, 0xf4, 0xf0, 0xff)),
            ("foreground", Rgba::from_u8(0x14, 0x14, 0x14, 0xff)),
            ("accent", Rgba::from_u8(0xc8, 0x19, 0x33, 0xff)),
            ("good", Rgba::from_u8(0x2f, 0x6f, 0x46, 0xff)),
            ("warn", Rgba::from_u8(0x8f, 0x5b, 0x12, 0xff)),
            ("bad", Rgba::from_u8(0xc4, 0x1e, 0x35, 0xff)),
            ("muted", Rgba::from_u8(0x6b, 0x6a, 0x65, 0xff)),
            ("surface", Rgba::from_u8(0xff, 0xff, 0xff, 0xff)),
        ];
        Self {
            colors: entries
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect(),
        }
    }

    /// Parses a TOML table of `token = "#rrggbb[aa]"` entries overlaid on the built-in dark palette.
    pub fn parse_toml(raw: &str) -> Result<Self, PaletteError> {
        let table: toml::Table =
            toml::from_str(raw).map_err(|e| PaletteError::InvalidToml(e.to_string()))?;
        let mut colors = Self::dark().colors;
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
            colors.insert(key, rgba);
        }
        Ok(Self { colors })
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
