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
    /// Sorted wallpaper image paths bundled under `<theme_dir>/backgrounds`.
    pub backgrounds: Vec<PathBuf>,
    /// Optional `#rrggbb` browser theme color parsed from `<theme_dir>/chromium.theme`.
    pub chromium_theme_color: Option<String>,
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
        backgrounds: Vec::new(),
        chromium_theme_color: None,
    })
}

/// Parses a `chromium.theme` RGB triplet (`r, g, b` with each channel in `0..=255`) into a
/// lowercase `#rrggbb` string.
#[must_use]
pub fn parse_chromium_theme_color(raw: &str) -> Option<String> {
    let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
    let [r_s, g_s, b_s] = parts.as_slice() else {
        return None;
    };
    let r = r_s.parse::<u8>().ok()?;
    let g = g_s.parse::<u8>().ok()?;
    let b = b_s.parse::<u8>().ok()?;
    Some(format!("#{r:02x}{g:02x}{b:02x}"))
}

fn scan_backgrounds(theme_dir: &Path) -> Vec<PathBuf> {
    let bg_dir = theme_dir.join("backgrounds");
    let Ok(entries) = std::fs::read_dir(bg_dir) else {
        return Vec::new();
    };
    let mut files: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_file() {
                return None;
            }
            let ext = path.extension()?.to_str()?.to_ascii_lowercase();
            let supported = matches!(
                ext.as_str(),
                "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "heic"
            );
            if !supported {
                return None;
            }
            let sort_name = path.file_name()?.to_str()?.to_owned();
            Some((sort_name, path))
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files.into_iter().map(|(_, path)| path).collect()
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

const CORE_MATCH_TOKENS: &[&str] = &[
    "background",
    "foreground",
    "accent",
    "surface",
    "good",
    "warn",
    "bad",
    "muted",
];

fn exact_theme_matches(theme: &Theme, palette: &Palette) -> bool {
    let p_colors = palette.colors();
    theme.colors.len() == p_colors.len()
        && theme
            .colors
            .iter()
            .all(|(k, v)| p_colors.get(k).is_some_and(|pv| pv.to_hex() == v.to_hex()))
}

fn core_theme_matches(theme: &Theme, palette: &Palette) -> bool {
    CORE_MATCH_TOKENS.iter().all(
        |token| match (theme.colors.get(*token), palette.get(token)) {
            (Some(a), Some(b)) => a.to_hex() == b.to_hex(),
            _ => false,
        },
    )
}

/// Returns the catalog identifier matching `theme`, preferring an exact full-map hex match and
/// falling back to a unique match across the core palette tokens.
#[must_use]
pub fn match_palette_id<'a>(theme: &Theme, catalog: &'a [NamedPalette]) -> Option<&'a str> {
    if let Some(exact) = catalog
        .iter()
        .find(|entry| exact_theme_matches(theme, &entry.palette))
    {
        return Some(exact.id.as_str());
    }
    let mut core_hits = catalog
        .iter()
        .filter(|entry| core_theme_matches(theme, &entry.palette));
    let first = core_hits.next()?;
    if core_hits.next().is_some() {
        None
    } else {
        Some(first.id.as_str())
    }
}

/// Loads built-in palettes and deterministically merges valid `*.toml` files and
/// `<name>/colors.toml` subdirectory themes from `dirs`.
///
/// Later directories override earlier directories when normalized ids collide, and any discovered
/// palette matching a built-in `id` replaces that built-in entry in place. New palettes are
/// appended sorted deterministically by `id`. Unreadable or invalid TOML files are skipped.
#[must_use]
pub fn load_catalog_from_dirs(dirs: &[&Path]) -> Vec<NamedPalette> {
    let mut catalog = builtin_palettes();
    let mut overrides: BTreeMap<String, NamedPalette> = BTreeMap::new();

    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };

        let mut candidates: Vec<(String, String, PathBuf, Option<PathBuf>)> = Vec::new();
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("toml") {
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                candidates.push((file_name.to_owned(), stem.to_owned(), path, None));
            } else if path.is_dir() {
                let colors_path = path.join("colors.toml");
                if colors_path.is_file()
                    && let Some(dir_name) = path.file_name().and_then(|s| s.to_str())
                {
                    candidates.push((
                        format!("{dir_name}/colors.toml"),
                        dir_name.to_owned(),
                        colors_path,
                        Some(path),
                    ));
                }
            }
        }
        candidates.sort_by(|a, b| a.0.cmp(&b.0));

        for (_sort_key, stem, path, theme_dir) in candidates {
            let id = normalize_id(&stem);
            if id.is_empty() {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&path) else {
                continue;
            };
            let name = display_name_from_stem(&stem);
            let Ok(mut parsed) = parse_named_palette(id.clone(), name, &raw) else {
                continue;
            };
            if let Some(ref bundle_dir) = theme_dir {
                parsed.backgrounds = scan_backgrounds(bundle_dir);
                parsed.chromium_theme_color =
                    std::fs::read_to_string(bundle_dir.join("chromium.theme"))
                        .ok()
                        .and_then(|raw_rgb| parse_chromium_theme_color(&raw_rgb));
            }
            overrides.insert(id, parsed);
        }
    }

    for entry in &mut catalog {
        if let Some(replacement) = overrides.remove(&entry.id) {
            *entry = replacement;
        }
    }
    catalog.extend(overrides.into_values());

    catalog
}

/// Loads built-in palettes and deterministically merges any valid palettes from `themes_dir`.
#[must_use]
pub fn load_catalog(themes_dir: Option<&Path>) -> Vec<NamedPalette> {
    match themes_dir {
        Some(dir) => load_catalog_from_dirs(&[dir]),
        None => load_catalog_from_dirs(&[]),
    }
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
