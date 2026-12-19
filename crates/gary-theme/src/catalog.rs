//! Curated built-in palettes and deterministic TOML theme catalog loader.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gary_config::{Palette, PaletteError, Theme};
use gary_types::Rgba;

const DARK_LUMINANCE_THRESHOLD: f64 = 0.45;

/// Named color palette entry shown in the theme picker.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedPalette {
    /// Stable lowercase identifier (for example `"tokyo-night"`).
    pub id: String,
    /// Human-readable display name (for example `"Tokyo Night"`).
    pub name: String,
    /// Parsed color palette tokens.
    pub palette: Palette,
    /// Whether the palette background is dark (`relative_luminance() < 0.45`).
    pub is_dark: bool,
}

impl NamedPalette {
    /// Resolves this palette into a [`Theme`] suitable for broadcasting on `garyd`.
    #[must_use]
    pub fn to_theme(&self) -> Theme {
        Theme::from_palette(&self.palette)
    }

    /// Returns the color for `token`, falling back to `fallback` when absent.
    #[must_use]
    pub fn color_or(&self, token: &str, fallback: Rgba) -> Rgba {
        self.palette.get(token).unwrap_or(fallback)
    }
}

/// Returns `true` when `palette`'s background luminance classifies it as a dark theme.
#[must_use]
pub fn is_dark_palette(palette: &Palette) -> bool {
    palette
        .get("background")
        .is_none_or(|bg| bg.relative_luminance() < DARK_LUMINANCE_THRESHOLD)
}

/// Parses a TOML palette string into a [`NamedPalette`] with an explicit identifier and name.
pub fn parse_named_palette(
    id: impl Into<String>,
    name: impl Into<String>,
    raw: &str,
) -> Result<NamedPalette, PaletteError> {
    let palette = Palette::parse_toml(raw)?;
    let is_dark = is_dark_palette(&palette);
    Ok(NamedPalette {
        id: id.into(),
        name: name.into(),
        palette,
        is_dark,
    })
}

#[expect(
    clippy::expect_used,
    reason = "curated built-in palette TOML literals are compile-time constants covered by tests"
)]
fn builtin_entry(id: &str, name: &str, raw: &str) -> NamedPalette {
    parse_named_palette(id, name, raw).expect("built-in curated palette TOML must be valid")
}

/// Returns the curated built-in dark and light palettes in deterministic display order.
#[must_use]
pub fn builtin_palettes() -> Vec<NamedPalette> {
    vec![
        builtin_entry(
            "tokyo-night",
            "Tokyo Night",
            r##"
mode = "dark"
background = "#1a1b26"
foreground = "#c0caf5"
accent = "#7aa2f7"
good = "#9ece6a"
warn = "#e0af68"
bad = "#f7768e"
muted = "#565f89"
surface = "#24283b"
"##,
        ),
        builtin_entry(
            "catppuccin-mocha",
            "Catppuccin Mocha",
            r##"
mode = "dark"
background = "#1e1e2e"
foreground = "#cdd6f4"
accent = "#89b4fa"
good = "#a6e3a1"
warn = "#f9e2af"
bad = "#f38ba8"
muted = "#6c7086"
surface = "#313244"
"##,
        ),
        builtin_entry(
            "rose-pine",
            "Rosé Pine",
            r##"
mode = "dark"
background = "#191724"
foreground = "#e0def4"
accent = "#c4a7e7"
good = "#9ccfd8"
warn = "#f6c177"
bad = "#eb6f92"
muted = "#6e6a86"
surface = "#1f1d2e"
"##,
        ),
        builtin_entry(
            "nord",
            "Nord",
            r##"
mode = "dark"
background = "#2e3440"
foreground = "#eceff4"
accent = "#88c0d0"
good = "#a3be8c"
warn = "#ebcb8b"
bad = "#bf616a"
muted = "#616e88"
surface = "#3b4252"
"##,
        ),
        builtin_entry(
            "gruvbox-dark",
            "Gruvbox Dark",
            r##"
mode = "dark"
background = "#282828"
foreground = "#ebdbb2"
accent = "#83a598"
good = "#b8bb26"
warn = "#fabd2f"
bad = "#fb4934"
muted = "#928374"
surface = "#3c3836"
"##,
        ),
        builtin_entry(
            "paper-light",
            "Paper Light",
            r##"
mode = "light"
background = "#f5f4f0"
foreground = "#1c1b19"
accent = "#2b59c3"
good = "#2e7d32"
warn = "#b26a00"
bad = "#c62828"
muted = "#6e6a63"
surface = "#eae7df"
"##,
        ),
        builtin_entry(
            "catppuccin-latte",
            "Catppuccin Latte",
            r##"
mode = "light"
background = "#eff1f5"
foreground = "#4c4f69"
accent = "#1e66f5"
good = "#40a02b"
warn = "#df8e1d"
bad = "#d20f39"
muted = "#8c8fa1"
surface = "#e6e9ef"
"##,
        ),
    ]
}

/// Loads built-in palettes and deterministically merges any valid `*.toml` palettes from
/// `themes_dir`.
///
/// User files are sorted lexicographically by file name. A user palette whose normalized file
/// stem matches a built-in `id` replaces that built-in entry in place; new user palettes are
/// appended in sorted order. Unreadable or invalid TOML files are skipped.
#[must_use]
pub fn load_catalog(themes_dir: Option<&Path>) -> Vec<NamedPalette> {
    let mut catalog = builtin_palettes();
    let Some(dir) = themes_dir else {
        return catalog;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return catalog;
    };

    let mut toml_paths: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("toml"))
        .filter_map(|path| {
            let file_name = path.file_name()?.to_str()?.to_owned();
            Some((file_name, path))
        })
        .collect();
    toml_paths.sort_by(|a, b| a.0.cmp(&b.0));

    let mut overrides: BTreeMap<String, NamedPalette> = BTreeMap::new();
    let mut extra_order: Vec<String> = Vec::new();
    for (_file_name, path) in toml_paths {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let id = normalize_id(stem);
        if id.is_empty() {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let name = display_name_from_stem(stem);
        let Ok(parsed) = parse_named_palette(id.clone(), name, &raw) else {
            continue;
        };
        if !overrides.contains_key(&id) {
            extra_order.push(id.clone());
        }
        overrides.insert(id, parsed);
    }

    for entry in &mut catalog {
        if let Some(replacement) = overrides.remove(&entry.id) {
            *entry = replacement;
        }
    }
    for id in extra_order {
        if let Some(added) = overrides.remove(&id) {
            catalog.push(added);
        }
    }

    catalog
}

fn normalize_id(stem: &str) -> String {
    let mut out = String::with_capacity(stem.len());
    let mut prev_dash = false;
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if (ch == '-' || ch == '_' || ch == ' ') && !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn display_name_from_stem(stem: &str) -> String {
    stem.split(['-', '_', ' '])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut word = first.to_uppercase().to_string();
                    word.push_str(chars.as_str());
                    word
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
