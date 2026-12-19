//! `theme.json` typed visual tokens exposed to Rune and `@gary/theme`.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

use gary_types::{
    BarBackground, ColorError, ColorExpr, InvariantViolation, Rgba, ensure, is_valid_color_token,
};
use serde::{Deserialize, Serialize};

use crate::palette::Palette;

/// Error parsing or resolving `theme.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeError {
    InvalidJson(String),
    InvalidColor { name: String, error: ColorError },
    InvalidDimension { field: &'static str, value: String },
    EmptyFontFamily(&'static str),
}

impl fmt::Display for ThemeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson(msg) => write!(f, "invalid theme.json: {msg}"),
            Self::InvalidColor { name, error } => write!(f, "theme color \"{name}\": {error}"),
            Self::InvalidDimension { field, value } => {
                write!(f, "theme.{field} has invalid value {value}")
            }
            Self::EmptyFontFamily(field) => write!(f, "theme.{field} must not be empty"),
        }
    }
}

impl Error for ThemeError {}

/// Font sizing tokens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FontTheme {
    pub family: String,
    pub mono_family: String,
    pub size: f64,
    pub small: f64,
    pub title: f64,
}

impl Default for FontTheme {
    fn default() -> Self {
        Self {
            family: "SF Pro".to_owned(),
            mono_family: "SF Mono".to_owned(),
            size: 13.0,
            small: 11.0,
            title: 15.0,
        }
    }
}

/// Spacing scale in logical points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpacingTheme {
    pub item: f64,
    pub section: f64,
    pub panel: f64,
}

impl Default for SpacingTheme {
    fn default() -> Self {
        Self {
            item: 6.0,
            section: 12.0,
            panel: 12.0,
        }
    }
}

/// Corner radii in logical points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RadiusTheme {
    pub item: f64,
    pub card: f64,
    pub panel: f64,
}

impl Default for RadiusTheme {
    fn default() -> Self {
        Self {
            item: 6.0,
            card: 10.0,
            panel: 14.0,
        }
    }
}

/// Built-in bar presentation parameters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BarTheme {
    pub height: f64,
    pub padding_x: f64,
    pub background: BarBackground,
    pub glassy_alpha: f64,
}

impl Default for BarTheme {
    fn default() -> Self {
        Self {
            height: 32.0,
            padding_x: 10.0,
            background: BarBackground::Glassy,
            glassy_alpha: 0.28,
        }
    }
}

/// Resolved shell theme ready for Rune and `@gary/theme`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Theme {
    pub colors: BTreeMap<String, Rgba>,
    pub font: FontTheme,
    pub spacing: SpacingTheme,
    pub radius: RadiusTheme,
    pub bar: BarTheme,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawTheme {
    #[serde(default)]
    colors: BTreeMap<String, String>,
    #[serde(default)]
    font: Option<FontTheme>,
    #[serde(default)]
    spacing: Option<SpacingTheme>,
    #[serde(default)]
    radius: Option<RadiusTheme>,
    #[serde(default)]
    bar: Option<BarTheme>,
}

impl Theme {
    /// Default theme derived from `palette`.
    #[must_use]
    pub fn from_palette(palette: &Palette) -> Self {
        Self {
            colors: palette.colors().clone(),
            font: FontTheme::default(),
            spacing: SpacingTheme::default(),
            radius: RadiusTheme::default(),
            bar: BarTheme::default(),
        }
    }

    /// Maximum depth of a color-token dependency chain resolved from `theme.json`.
    pub const MAX_RESOLVE_DEPTH: usize = 64;

    /// Verifies resolved theme values stay within their documented ranges and color tokens.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(!self.colors.is_empty(), "Theme", || {
            "colors map is empty".into()
        })?;
        for (name, color) in &self.colors {
            ensure(is_valid_color_token(name), "Theme", || {
                format!("invalid color token name {name:?}")
            })?;
            ensure(
                color.r().is_finite()
                    && color.g().is_finite()
                    && color.b().is_finite()
                    && color.a().is_finite()
                    && (0.0..=1.0).contains(&color.r())
                    && (0.0..=1.0).contains(&color.g())
                    && (0.0..=1.0).contains(&color.b())
                    && (0.0..=1.0).contains(&color.a()),
                "Theme",
                || format!("color {name} has out-of-range channels"),
            )?;
        }
        ensure(!self.font.family.trim().is_empty(), "Theme", || {
            "font.family is empty".into()
        })?;
        ensure(!self.font.mono_family.trim().is_empty(), "Theme", || {
            "font.monoFamily is empty".into()
        })?;
        ensure(is_positive_dim(self.font.size), "Theme", || {
            format!("font.size {} out of range", self.font.size)
        })?;
        ensure(is_positive_dim(self.font.small), "Theme", || {
            format!("font.small {} out of range", self.font.small)
        })?;
        ensure(is_positive_dim(self.font.title), "Theme", || {
            format!("font.title {} out of range", self.font.title)
        })?;
        ensure(is_non_negative_dim(self.spacing.item), "Theme", || {
            format!("spacing.item {} out of range", self.spacing.item)
        })?;
        ensure(is_non_negative_dim(self.spacing.section), "Theme", || {
            format!("spacing.section {} out of range", self.spacing.section)
        })?;
        ensure(is_non_negative_dim(self.spacing.panel), "Theme", || {
            format!("spacing.panel {} out of range", self.spacing.panel)
        })?;
        ensure(is_non_negative_dim(self.radius.item), "Theme", || {
            format!("radius.item {} out of range", self.radius.item)
        })?;
        ensure(is_non_negative_dim(self.radius.card), "Theme", || {
            format!("radius.card {} out of range", self.radius.card)
        })?;
        ensure(is_non_negative_dim(self.radius.panel), "Theme", || {
            format!("radius.panel {} out of range", self.radius.panel)
        })?;
        ensure(is_positive_dim(self.bar.height), "Theme", || {
            format!("bar.height {} out of range", self.bar.height)
        })?;
        ensure(is_non_negative_dim(self.bar.padding_x), "Theme", || {
            format!("bar.paddingX {} out of range", self.bar.padding_x)
        })?;
        ensure(
            self.bar.glassy_alpha.is_finite() && (0.0..=0.35).contains(&self.bar.glassy_alpha),
            "Theme",
            || format!("bar.glassyAlpha {} out of range", self.bar.glassy_alpha),
        )?;
        Ok(())
    }

    /// Parses `theme.json` and resolves color expressions in dependency order (order-independent,
    /// with explicit cycle detection and override shadowing over `palette`).
    pub fn parse_json(raw: &str, palette: &Palette) -> Result<Self, ThemeError> {
        let parsed: RawTheme =
            serde_json::from_str(raw).map_err(|e| ThemeError::InvalidJson(e.to_string()))?;

        let mut exprs = BTreeMap::new();
        for (name, expr_str) in parsed.colors {
            if !is_valid_color_token(&name) {
                return Err(ThemeError::InvalidColor {
                    name: name.clone(),
                    error: ColorError::InvalidSyntax(name),
                });
            }
            let expr = ColorExpr::parse(&expr_str).map_err(|error| ThemeError::InvalidColor {
                name: name.clone(),
                error,
            })?;
            exprs.insert(name, expr);
        }

        let mut resolved = BTreeMap::new();
        let mut visiting = BTreeSet::new();
        let names: Vec<String> = exprs.keys().cloned().collect();
        for name in &names {
            resolve_theme_color(
                name,
                &exprs,
                palette.colors(),
                &mut visiting,
                &mut resolved,
                1,
            )
            .map_err(|error| ThemeError::InvalidColor {
                name: name.clone(),
                error,
            })?;
        }

        let mut colors = palette.colors().clone();
        colors.extend(
            resolved
                .into_iter()
                .map(|(name, entry)| (name, entry.color)),
        );

        let font = parsed.font.unwrap_or_default();
        let spacing = parsed.spacing.unwrap_or_default();
        let radius = parsed.radius.unwrap_or_default();
        let mut bar = parsed.bar.unwrap_or_default();

        if font.family.trim().is_empty() {
            return Err(ThemeError::EmptyFontFamily("font.family"));
        }
        if font.mono_family.trim().is_empty() {
            return Err(ThemeError::EmptyFontFamily("font.monoFamily"));
        }
        validate_positive("font.size", font.size)?;
        validate_positive("font.small", font.small)?;
        validate_positive("font.title", font.title)?;
        validate_non_negative("spacing.item", spacing.item)?;
        validate_non_negative("spacing.section", spacing.section)?;
        validate_non_negative("spacing.panel", spacing.panel)?;
        validate_non_negative("radius.item", radius.item)?;
        validate_non_negative("radius.card", radius.card)?;
        validate_non_negative("radius.panel", radius.panel)?;
        validate_positive("bar.height", bar.height)?;
        validate_non_negative("bar.paddingX", bar.padding_x)?;
        if !bar.glassy_alpha.is_finite() || !(0.0..=1.0).contains(&bar.glassy_alpha) {
            return Err(ThemeError::InvalidDimension {
                field: "bar.glassyAlpha",
                value: bar.glassy_alpha.to_string(),
            });
        }
        bar.glassy_alpha = bar.glassy_alpha.min(0.35);

        Ok(Self {
            colors,
            font,
            spacing,
            radius,
            bar,
        })
    }
}

#[derive(Debug, Clone, Copy)]
struct ResolvedColor {
    color: Rgba,
    chain_depth: usize,
}

fn resolve_theme_color(
    name: &str,
    exprs: &BTreeMap<String, ColorExpr>,
    palette: &BTreeMap<String, Rgba>,
    visiting: &mut BTreeSet<String>,
    resolved: &mut BTreeMap<String, ResolvedColor>,
    path_depth: usize,
) -> Result<(Rgba, usize), ColorError> {
    if path_depth > Theme::MAX_RESOLVE_DEPTH {
        return Err(ColorError::MaxDepthExceeded);
    }
    if let Some(entry) = resolved.get(name) {
        let total_depth = path_depth
            .saturating_sub(1)
            .saturating_add(entry.chain_depth);
        if total_depth > Theme::MAX_RESOLVE_DEPTH {
            return Err(ColorError::MaxDepthExceeded);
        }
        return Ok((entry.color, entry.chain_depth));
    }
    let Some(expr) = exprs.get(name) else {
        return palette
            .get(name)
            .copied()
            .map(|color| (color, 0))
            .ok_or_else(|| ColorError::UnknownToken(name.to_owned()));
    };
    if !visiting.insert(name.to_owned()) {
        return Err(ColorError::CyclicReference(name.to_owned()));
    }
    let mut max_dep_depth = 0usize;
    let value = expr.evaluate_with(&mut |dep| {
        if dep == name {
            return Err(ColorError::CyclicReference(name.to_owned()));
        }
        let (color, dep_depth) = resolve_theme_color(
            dep,
            exprs,
            palette,
            visiting,
            resolved,
            path_depth.saturating_add(1),
        )?;
        max_dep_depth = max_dep_depth.max(dep_depth);
        Ok(color)
    });
    visiting.remove(name);
    let color = value?;
    let chain_depth = 1usize.saturating_add(max_dep_depth);
    let total_depth = path_depth.saturating_sub(1).saturating_add(chain_depth);
    if total_depth > Theme::MAX_RESOLVE_DEPTH {
        return Err(ColorError::MaxDepthExceeded);
    }
    resolved.insert(name.to_owned(), ResolvedColor { color, chain_depth });
    Ok((color, chain_depth))
}

fn is_positive_dim(value: f64) -> bool {
    value.is_finite() && value > 0.0 && value <= 512.0
}

fn is_non_negative_dim(value: f64) -> bool {
    value.is_finite() && (0.0..=512.0).contains(&value)
}

fn validate_positive(field: &'static str, value: f64) -> Result<(), ThemeError> {
    if is_positive_dim(value) {
        Ok(())
    } else {
        Err(ThemeError::InvalidDimension {
            field,
            value: value.to_string(),
        })
    }
}

fn validate_non_negative(field: &'static str, value: f64) -> Result<(), ThemeError> {
    if is_non_negative_dim(value) {
        Ok(())
    } else {
        Err(ThemeError::InvalidDimension {
            field,
            value: value.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_token_chain_exceeding_cap_fails_without_overflowing() {
        let palette = Palette::default();
        let mut colors = serde_json::Map::new();
        colors.insert(
            "c0".to_owned(),
            serde_json::Value::String("#112233".to_owned()),
        );
        for i in 1..1000 {
            colors.insert(
                format!("c{i}"),
                serde_json::Value::String(format!("lighten(c{}, 0.01)", i - 1)),
            );
        }
        let raw = serde_json::json!({ "colors": colors }).to_string();
        let err = Theme::parse_json(&raw, &palette).expect_err("deep chain must be rejected");
        assert!(matches!(
            err,
            ThemeError::InvalidColor {
                error: ColorError::MaxDepthExceeded,
                ..
            }
        ));
    }

    #[test]
    fn parsed_and_default_themes_satisfy_invariants() {
        let palette = Palette::default();
        let parsed = Theme::parse_json("{}", &palette).expect("default theme");
        parsed.check_invariants().expect("invariants");
        Theme::from_palette(&palette)
            .check_invariants()
            .expect("invariants");
    }
}
