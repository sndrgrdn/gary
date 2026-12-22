//! Deterministic Gary theme catalog loader, full palette alias/derivation, and `state.json`
//! wallpaper cycling persistence.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use gary_config::{Palette, Theme};
use gary_types::Rgba;
use serde::{Deserialize, Serialize};

const DARK_RGB_SUM_THRESHOLD: u16 = 382;
const DEFAULT_DARK_BG: &str = "#1a1b26";
const DEFAULT_DARK_FG: &str = "#c0caf5";
const DEFAULT_LIGHT_BG: &str = "#f5f5f7";
const DEFAULT_LIGHT_FG: &str = "#1d1d1f";

/// Light or dark theme appearance classification.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    /// Returns the lowercase wire label (`"dark"` or `"light"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }
}

/// Persisted active theme and per-theme background index (`theme/state.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeStateFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub backgrounds: BTreeMap<String, usize>,
}

/// Fully resolved named theme entry displayed in the cover-flow picker.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedPalette {
    /// Stable normalized lowercase identifier (e.g. `"kanagawa-dragon-v2"`).
    pub id: String,
    /// Human-readable display name (e.g. `"Kanagawa Dragon V2"`).
    pub name: String,
    /// Full resolved hex color map (`background`, `foreground`, `accent`, ANSI, bright, etc.).
    pub colors: BTreeMap<String, String>,
    /// Gary [`Palette`] parsed from the resolved core tokens.
    pub palette: Palette,
    /// Appearance mode derived from `mode`, `theme_type`, `light.mode`, or background luminance.
    pub mode: ThemeMode,
    /// Optional preview artwork image (`preview.png`, falling back to first sorted background).
    pub preview: Option<PathBuf>,
    /// Sorted wallpaper image paths under `<theme_dir>/backgrounds`.
    pub backgrounds: Vec<PathBuf>,
    /// Optional menu bar background alpha from `<theme_dir>/shell.toml` `[bar] background-alpha`.
    pub bar_alpha: Option<f64>,
    /// Optional `#rrggbb` browser color parsed from `<theme_dir>/chromium.theme`.
    pub browser_color: Option<String>,
}

impl NamedPalette {
    /// Converts this entry into a [`Theme`] ready for live preview or commit.
    #[must_use]
    pub fn to_theme(&self) -> Theme {
        let mut theme = Theme::from_palette(&self.palette);
        if let Some(alpha) = self.bar_alpha
            && alpha.is_finite()
        {
            theme.bar.glassy_alpha = alpha.clamp(0.0, 1.0);
        }
        theme
    }

    /// Returns the hex color string for `key` if present.
    #[must_use]
    pub fn hex(&self, key: &str) -> Option<&str> {
        self.colors.get(key).map(String::as_str)
    }

    /// Returns the resolved [`Rgba`] color for `key`, falling back to `fallback`.
    #[must_use]
    pub fn rgba_or(&self, key: &str, fallback: Rgba) -> Rgba {
        self.colors
            .get(key)
            .and_then(|raw| parse_hex_rgb(raw))
            .map_or(fallback, |[r, g, b]| Rgba::from_u8(r, g, b, 255))
    }

    /// Returns the active background image path for `index`, wrapping cleanly over `backgrounds`.
    #[must_use]
    pub fn background_at(&self, index: usize) -> Option<&Path> {
        if self.backgrounds.is_empty() {
            return None;
        }
        self.backgrounds
            .get(index % self.backgrounds.len())
            .map(PathBuf::as_path)
    }
}

/// Returns `true` when `palette` classifies as a dark theme.
#[must_use]
pub fn is_dark_palette(palette: &Palette) -> bool {
    palette
        .get("background")
        .is_none_or(|bg| bg.relative_luminance() < 0.45)
}

/// Parses a `#rrggbb` hex color string into `[r, g, b]`.
#[must_use]
pub fn parse_hex_rgb(raw: &str) -> Option<[u8; 3]> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some([r, g, b])
}

/// Linearly blends two `#rrggbb` hex strings by `fraction` in `0.0..=1.0`.
#[must_use]
pub fn mix_hex(start: &str, end: &str, fraction: f64) -> String {
    let f = fraction.clamp(0.0, 1.0);
    let Some([ar, ag, ab]) = parse_hex_rgb(start) else {
        return start.to_owned();
    };
    let Some([br, bg, bb]) = parse_hex_rgb(end) else {
        return start.to_owned();
    };
    let mix = |a: u8, b: u8| -> u8 {
        ((f64::from(a) * (1.0 - f) + f64::from(b) * f).round()).clamp(0.0, 255.0) as u8
    };
    format!("#{:02x}{:02x}{:02x}", mix(ar, br), mix(ag, bg), mix(ab, bb))
}

fn parse_raw_kv(raw: &str) -> BTreeMap<String, String> {
    let mut colors = BTreeMap::new();
    for line in raw.lines() {
        let mut parts = line.splitn(2, '=');
        let Some(raw_key) = parts.next() else {
            continue;
        };
        let key: String = raw_key
            .chars()
            .filter(|c| !matches!(c, '"' | '\'' | ' ' | '\t'))
            .collect();
        if key.is_empty() || key.starts_with('#') {
            continue;
        }
        let raw_val = parts.next().unwrap_or("");
        let value = if let Some(pos) = raw_val.find(['"', '\'']) {
            let rest = &raw_val[pos + 1..];
            match rest.find(['"', '\'']) {
                Some(end) => rest[..end].to_owned(),
                None => rest.trim().to_owned(),
            }
        } else {
            raw_val.trim().to_owned()
        };
        let key_ok = key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
        let val_ok = value.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'#' | b'(' | b')' | b',' | b'.' | b'_' | b'+' | b'/' | b'%' | b' ' | b'-'
                )
        });
        if key_ok && val_ok && !value.is_empty() {
            colors.insert(key, value);
        }
    }
    colors
}

fn has_key(map: &BTreeMap<String, String>, key: &str) -> bool {
    map.get(key).is_some_and(|v| !v.is_empty())
}

fn alias(map: &mut BTreeMap<String, String>, dst: &str, src: &str) {
    if !has_key(map, dst)
        && let Some(val) = map.get(src).filter(|v| !v.is_empty()).cloned()
    {
        map.insert(dst.to_owned(), val);
    }
}

fn first_set(map: &BTreeMap<String, String>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| map.get(*k).filter(|v| !v.is_empty()).cloned())
}

/// Parses `colors.toml` text with full alias and derivation parity against the reference picker.
#[must_use]
pub fn parse_colors_toml(
    raw: &str,
    light_mode_file: bool,
) -> Option<(BTreeMap<String, String>, ThemeMode)> {
    let mut c = parse_raw_kv(raw);
    if c.is_empty() {
        return None;
    }

    let legacy_pairs = [
        ("background", "bg"),
        ("dark_background", "dark_bg"),
        ("darker_background", "darker_bg"),
        ("lighter_background", "lighter_bg"),
        ("foreground", "fg"),
        ("dark_foreground", "dark_fg"),
        ("light_foreground", "light_fg"),
        ("bright_foreground", "bright_fg"),
    ];
    for (full, short) in legacy_pairs {
        alias(&mut c, full, short);
    }

    alias(&mut c, "background", "color0");
    alias(&mut c, "foreground", "color7");

    let mode = detect_mode(&c, light_mode_file);
    let default_bg = match mode {
        ThemeMode::Dark => DEFAULT_DARK_BG,
        ThemeMode::Light => DEFAULT_LIGHT_BG,
    };
    let default_fg = match mode {
        ThemeMode::Dark => DEFAULT_DARK_FG,
        ThemeMode::Light => DEFAULT_LIGHT_FG,
    };
    if !has_key(&c, "background") {
        c.insert("background".to_owned(), default_bg.to_owned());
    }
    if !has_key(&c, "foreground") {
        c.insert("foreground".to_owned(), default_fg.to_owned());
    }

    if let Some(bg) = c.get("background").cloned() {
        c.insert("color0".to_owned(), bg);
    }
    if let Some(fg) = c.get("foreground").cloned() {
        c.insert("color7".to_owned(), fg);
    }

    let color_aliases = [
        ("red", "color1"),
        ("green", "color2"),
        ("yellow", "color3"),
        ("blue", "color4"),
        ("magenta", "color5"),
        ("cyan", "color6"),
        ("bright_red", "color9"),
        ("bright_green", "color10"),
        ("bright_yellow", "color11"),
        ("bright_blue", "color12"),
        ("bright_magenta", "color13"),
        ("bright_cyan", "color14"),
    ];
    for (semantic, ansi) in color_aliases {
        alias(&mut c, semantic, ansi);
    }
    alias(&mut c, "magenta", "purple");
    alias(&mut c, "bright_magenta", "bright_purple");

    if !has_key(&c, "light_foreground")
        && let Some(v) = first_set(&c, &["color7", "foreground"])
    {
        c.insert("light_foreground".to_owned(), v);
    }
    if !has_key(&c, "bright_foreground")
        && let Some(v) = first_set(&c, &["color15", "foreground"])
    {
        c.insert("bright_foreground".to_owned(), v);
    }
    if let Some(bright_fg) = c.get("bright_foreground").cloned() {
        c.insert("cursor".to_owned(), bright_fg.clone());
        c.insert("selection_foreground".to_owned(), bright_fg);
    }
    if !has_key(&c, "lighter_background")
        && let Some(v) = first_set(&c, &["color0", "background"])
    {
        c.insert("lighter_background".to_owned(), v);
    }
    if !has_key(&c, "dark_foreground")
        && let Some(v) = first_set(&c, &["color8", "foreground"])
    {
        c.insert("dark_foreground".to_owned(), v);
    }
    if !has_key(&c, "muted")
        && let Some(v) = first_set(&c, &["color8", "dark_foreground"])
    {
        c.insert("muted".to_owned(), v);
    }
    if !has_key(&c, "selection")
        && let Some(v) = first_set(
            &c,
            &["selection_background", "color8", "color0", "background"],
        )
    {
        c.insert("selection".to_owned(), v);
    }
    alias(&mut c, "selection_background", "selection");
    alias(&mut c, "orange", "yellow");
    if !has_key(&c, "brown")
        && let Some(orange) = c.get("orange").cloned()
    {
        c.insert("brown".to_owned(), mix_hex(&orange, "#000000", 0.50));
    }
    if !has_key(&c, "dark_background")
        && let Some(bg) = c.get("background").cloned()
    {
        c.insert("dark_background".to_owned(), mix_hex(&bg, "#000000", 0.25));
    }
    if !has_key(&c, "darker_background")
        && let Some(bg) = c.get("background").cloned()
    {
        c.insert(
            "darker_background".to_owned(),
            mix_hex(&bg, "#000000", 0.50),
        );
    }
    for base in ["red", "yellow", "green", "cyan", "blue", "magenta"] {
        let bright = format!("bright_{base}");
        if !has_key(&c, &bright)
            && let Some(val) = c.get(base).cloned()
        {
            c.insert(bright, mix_hex(&val, "#ffffff", 0.20));
        }
    }
    alias(&mut c, "purple", "magenta");
    alias(&mut c, "bright_purple", "bright_magenta");

    let ansi_back = [
        ("color0", "background"),
        ("color1", "red"),
        ("color2", "green"),
        ("color3", "yellow"),
        ("color4", "blue"),
        ("color5", "magenta"),
        ("color6", "cyan"),
        ("color7", "foreground"),
        ("color8", "muted"),
        ("color9", "bright_red"),
        ("color10", "bright_green"),
        ("color11", "bright_yellow"),
        ("color12", "bright_blue"),
        ("color13", "bright_magenta"),
        ("color14", "bright_cyan"),
        ("color15", "bright_foreground"),
    ];
    for (ansi, semantic) in ansi_back {
        alias(&mut c, ansi, semantic);
    }
    alias(&mut c, "accent", "color4");

    for (full, short) in legacy_pairs {
        if let Some(val) = c.get(full).filter(|v| !v.is_empty()).cloned() {
            c.insert(short.to_owned(), val);
        }
    }

    let mode_str = mode.as_str().to_owned();
    c.insert("mode".to_owned(), mode_str.clone());
    c.insert("theme_type".to_owned(), mode_str);

    parse_hex_rgb(c.get("background").map_or("", String::as_str))?;
    Some((c, mode))
}

fn detect_mode(c: &BTreeMap<String, String>, light_mode_file: bool) -> ThemeMode {
    for key in ["mode", "theme_type"] {
        if let Some(val) = c.get(key) {
            if val.eq_ignore_ascii_case("light") {
                return ThemeMode::Light;
            }
            if val.eq_ignore_ascii_case("dark") {
                return ThemeMode::Dark;
            }
        }
    }
    if light_mode_file {
        return ThemeMode::Light;
    }
    if let Some([r, g, b]) = c.get("background").and_then(|s| parse_hex_rgb(s))
        && u16::from(r) + u16::from(g) + u16::from(b) > DARK_RGB_SUM_THRESHOLD
    {
        return ThemeMode::Light;
    }
    ThemeMode::Dark
}

fn build_palette_from_colors(
    colors: &BTreeMap<String, String>,
    mode: ThemeMode,
) -> Option<Palette> {
    let pick = |k: &str, fallback: &str| -> String {
        colors
            .get(k)
            .filter(|v| parse_hex_rgb(v).is_some())
            .cloned()
            .unwrap_or_else(|| fallback.to_owned())
    };
    let bg = pick("background", DEFAULT_DARK_BG);
    let fg = pick("foreground", DEFAULT_DARK_FG);
    let accent = pick("accent", "#7aa2f7");
    let good = pick("green", "#9ece6a");
    let warn = pick("yellow", "#e0af68");
    let bad = pick("red", "#f7768e");
    let muted = pick("muted", "#565f89");
    let surface = pick("lighter_background", &bg);
    let toml_text = format!(
        "mode = \"{}\"\nbackground = \"{bg}\"\nforeground = \"{fg}\"\naccent = \"{accent}\"\ngood = \"{good}\"\nwarn = \"{warn}\"\nbad = \"{bad}\"\nmuted = \"{muted}\"\nsurface = \"{surface}\"\n",
        mode.as_str()
    );
    Palette::parse_toml(&toml_text).ok()
}

fn parse_bar_alpha(shell_toml: &str) -> Option<f64> {
    let value: toml::Value = toml::from_str(shell_toml).ok()?;
    let bar = value.get("bar")?;
    let raw = bar
        .get("background-alpha")
        .or_else(|| bar.get("background_alpha"))?;
    raw.as_float()
        .or_else(|| raw.as_integer().map(|n| n as f64))
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.0, 1.0))
}

fn parse_browser_color(raw: &str) -> Option<String> {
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
    let Ok(entries) = fs::read_dir(bg_dir) else {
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
            let name = path.file_name()?.to_str()?.to_owned();
            Some((name, path))
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files.into_iter().map(|(_, p)| p).collect()
}

/// Loads a theme catalog deterministically from `dirs` (earlier directories override later ones
/// when normalized ids collide).
///
/// Typical order: `[user_themes_dir, pristine_themes_dir]`.
#[must_use]
pub fn load_catalog_from_dirs(dirs: &[&Path]) -> Vec<NamedPalette> {
    let mut by_id: BTreeMap<String, NamedPalette> = BTreeMap::new();
    for dir in dirs.iter().rev() {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        let mut candidates: Vec<(String, String, PathBuf, Option<PathBuf>)> = Vec::new();
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                let colors_path = path.join("colors.toml");
                if colors_path.is_file()
                    && let Some(name) = path.file_name().and_then(|s| s.to_str())
                {
                    candidates.push((
                        format!("{name}/colors.toml"),
                        name.to_owned(),
                        colors_path,
                        Some(path),
                    ));
                }
            } else if path.is_file()
                && path.extension().and_then(|e| e.to_str()) == Some("toml")
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                && let Some(file_name) = path.file_name().and_then(|s| s.to_str())
            {
                candidates.push((file_name.to_owned(), stem.to_owned(), path, None));
            }
        }
        candidates.sort_by(|a, b| a.0.cmp(&b.0));

        for (_sort, stem, colors_path, bundle_dir) in candidates {
            let id = normalize_id(&stem);
            if id.is_empty() {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&colors_path) else {
                continue;
            };
            let light_mode_file = bundle_dir
                .as_ref()
                .is_some_and(|d| d.join("light.mode").is_file());
            let Some((colors, mode)) = parse_colors_toml(&raw, light_mode_file) else {
                continue;
            };
            let Some(palette) = build_palette_from_colors(&colors, mode) else {
                continue;
            };
            let backgrounds = bundle_dir
                .as_deref()
                .map_or_else(Vec::new, scan_backgrounds);
            let preview = bundle_dir
                .as_ref()
                .map(|d| d.join("preview.png"))
                .filter(|p| p.is_file())
                .or_else(|| backgrounds.first().cloned());
            let bar_alpha = bundle_dir
                .as_ref()
                .and_then(|d| fs::read_to_string(d.join("shell.toml")).ok())
                .and_then(|s| parse_bar_alpha(&s));
            let browser_color = bundle_dir
                .as_ref()
                .and_then(|d| fs::read_to_string(d.join("chromium.theme")).ok())
                .and_then(|s| parse_browser_color(&s));
            by_id.insert(
                id.clone(),
                NamedPalette {
                    id,
                    name: display_name_from_stem(&stem),
                    colors,
                    palette,
                    mode,
                    preview,
                    backgrounds,
                    bar_alpha,
                    browser_color,
                },
            );
        }
    }
    by_id.into_values().collect()
}

/// Reads persisted theme state from `path`, returning defaults when absent or invalid.
#[must_use]
pub fn load_theme_state(path: &Path) -> ThemeStateFile {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// Atomically writes `state` as pretty JSON to `path`.
pub fn save_theme_state(path: &Path, state: &ThemeStateFile) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let data = serde_json::to_vec_pretty(state)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let mut file = fs::File::create(&tmp)?;
    file.write_all(&data)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path)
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

/// Converts a kebab/snake-case directory stem into a title-cased theme name,
/// stripping trailing version suffixes such as `V2` or `V3`.
#[must_use]
pub fn display_name_from_stem(stem: &str) -> String {
    let mut words: Vec<String> = stem
        .split(['-', '_', ' '])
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
        .collect();
    if words.len() > 1
        && let Some(last) = words.last()
        && matches!(last.as_str(), "V2" | "V3")
    {
        words.pop();
    }
    words.join(" ")
}

/// Returns the default Gary user themes dir and pristine themes dir under `home`/`support_dir`.
#[must_use]
pub fn default_theme_dirs(home: &Path, support_dir: &Path) -> [PathBuf; 2] {
    [
        home.join(".config").join("gary").join("themes"),
        support_dir.join("theme").join("pristine"),
    ]
}
