//! sRGB colors, recursive color expressions, and WCAG 2.1 AAA contrast solving.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

/// Errors returned when parsing or evaluating a color expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColorError {
    InvalidHex(String),
    UnknownToken(String),
    InvalidSyntax(String),
    MaxDepthExceeded,
    InvalidFactor(String),
    CyclicReference(String),
}

impl fmt::Display for ColorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHex(s) => write!(f, "invalid hex color \"{s}\""),
            Self::UnknownToken(s) => write!(f, "unknown color token \"{s}\""),
            Self::InvalidSyntax(s) => write!(f, "invalid color expression \"{s}\""),
            Self::MaxDepthExceeded => {
                f.write_str("color expression exceeded maximum nesting depth")
            }
            Self::InvalidFactor(s) => write!(f, "invalid color factor \"{s}\""),
            Self::CyclicReference(s) => write!(f, "cyclic color token reference \"{s}\""),
        }
    }
}

impl Error for ColorError {}

/// sRGB color with normalized channels guaranteed in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Rgba {
    r: f64,
    g: f64,
    b: f64,
    a: f64,
}

#[derive(Deserialize)]
struct RawRgba {
    r: f64,
    g: f64,
    b: f64,
    #[serde(default = "default_alpha")]
    a: f64,
}

const fn default_alpha() -> f64 {
    1.0
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawRgba::deserialize(deserializer)?;
        if !(raw.r.is_finite() && raw.g.is_finite() && raw.b.is_finite() && raw.a.is_finite()) {
            return Err(serde::de::Error::custom("RGBA channels must be finite"));
        }
        Ok(Self::new(raw.r, raw.g, raw.b, raw.a))
    }
}

impl Rgba {
    pub const BLACK: Self = Self::rgb(0.0, 0.0, 0.0);
    pub const WHITE: Self = Self::rgb(1.0, 1.0, 1.0);
    pub const TRANSPARENT: Self = Self {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };

    /// Creates a clamped RGBA color (`0.0..=1.0` per channel).
    #[must_use]
    pub const fn new(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self {
            r: clamp01(r),
            g: clamp01(g),
            b: clamp01(b),
            a: clamp01(a),
        }
    }

    #[must_use]
    pub const fn rgb(r: f64, g: f64, b: f64) -> Self {
        Self::new(r, g, b, 1.0)
    }

    #[must_use]
    pub const fn r(self) -> f64 {
        self.r
    }

    #[must_use]
    pub const fn g(self) -> f64 {
        self.g
    }

    #[must_use]
    pub const fn b(self) -> f64 {
        self.b
    }

    #[must_use]
    pub const fn a(self) -> f64 {
        self.a
    }

    #[must_use]
    pub fn from_u8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self::new(
            f64::from(r) / 255.0,
            f64::from(g) / 255.0,
            f64::from(b) / 255.0,
            f64::from(a) / 255.0,
        )
    }

    /// Parses `#RGB`, `#RGBA`, `#RRGGBB`, or `#RRGGBBAA`.
    pub fn parse_hex(raw: &str) -> Result<Self, ColorError> {
        let Some(hex) = raw.strip_prefix('#') else {
            return Err(ColorError::InvalidHex(raw.to_owned()));
        };
        let bytes = hex.as_bytes();
        let nibble = |b: u8| -> Option<u8> {
            match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                b'A'..=b'F' => Some(b - b'A' + 10),
                _ => None,
            }
        };
        let pair = |hi: u8, lo: u8| -> Option<u8> { Some((nibble(hi)? << 4) | nibble(lo)?) };
        match *bytes {
            [r, g, b] => {
                let (Some(r), Some(g), Some(b)) = (pair(r, r), pair(g, g), pair(b, b)) else {
                    return Err(ColorError::InvalidHex(raw.to_owned()));
                };
                Ok(Self::from_u8(r, g, b, 255))
            }
            [r, g, b, a] => {
                let (Some(r), Some(g), Some(b), Some(a)) =
                    (pair(r, r), pair(g, g), pair(b, b), pair(a, a))
                else {
                    return Err(ColorError::InvalidHex(raw.to_owned()));
                };
                Ok(Self::from_u8(r, g, b, a))
            }
            [r1, r2, g1, g2, b1, b2] => {
                let (Some(r), Some(g), Some(b)) = (pair(r1, r2), pair(g1, g2), pair(b1, b2)) else {
                    return Err(ColorError::InvalidHex(raw.to_owned()));
                };
                Ok(Self::from_u8(r, g, b, 255))
            }
            [r1, r2, g1, g2, b1, b2, a1, a2] => {
                let (Some(r), Some(g), Some(b), Some(a)) =
                    (pair(r1, r2), pair(g1, g2), pair(b1, b2), pair(a1, a2))
                else {
                    return Err(ColorError::InvalidHex(raw.to_owned()));
                };
                Ok(Self::from_u8(r, g, b, a))
            }
            _ => Err(ColorError::InvalidHex(raw.to_owned())),
        }
    }

    /// Formats as `#RRGGBB` when opaque, or `#RRGGBBAA` when translucent.
    #[must_use]
    pub fn to_hex(self) -> String {
        let r = (self.r * 255.0).round() as u8;
        let g = (self.g * 255.0).round() as u8;
        let b = (self.b * 255.0).round() as u8;
        let a = (self.a * 255.0).round() as u8;
        if a == 255 {
            format!("#{r:02x}{g:02x}{b:02x}")
        } else {
            format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
        }
    }

    /// Returns this color with its alpha replaced by `alpha` (clamped to `0..=1`).
    #[must_use]
    pub const fn with_alpha(self, alpha: f64) -> Self {
        Self::new(self.r, self.g, self.b, alpha)
    }

    /// Linearly interpolates towards `other` by `t` in `0..=1`.
    #[must_use]
    pub fn mix(self, other: Self, t: f64) -> Self {
        let t = clamp01(t);
        Self::new(
            self.r + (other.r - self.r) * t,
            self.g + (other.g - self.g) * t,
            self.b + (other.b - self.b) * t,
            self.a + (other.a - self.a) * t,
        )
    }

    /// WCAG 2.1 relative luminance in `0.0..=1.0`.
    #[must_use]
    pub fn relative_luminance(self) -> f64 {
        fn lin(c: f64) -> f64 {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * lin(self.r) + 0.7152 * lin(self.g) + 0.0722 * lin(self.b)
    }

    /// WCAG 2.1 contrast ratio in `1.0..=21.0` (order-independent).
    #[must_use]
    pub fn contrast_ratio(self, other: Self) -> f64 {
        let l1 = self.relative_luminance();
        let l2 = other.relative_luminance();
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Tints toward white or shades toward black by the least amount reaching `target` contrast
    /// against `background` (for example `7.0` for WCAG AAA on a clear bar).
    ///
    /// Non-finite or `<= 1.0` targets return `self` unchanged.
    #[must_use]
    pub fn ensure_contrast(self, background: Self, target: f64) -> Self {
        if !target.is_finite() || target <= 1.0 || self.contrast_ratio(background) >= target {
            return self;
        }
        let toward_white = Self::WHITE.contrast_ratio(background);
        let toward_black = Self::BLACK.contrast_ratio(background);
        let goal = if toward_white >= toward_black {
            Self::WHITE
        } else {
            Self::BLACK
        };
        if goal.contrast_ratio(background) < target {
            return goal.with_alpha(self.a);
        }
        let mut lo = 0.0_f64;
        let mut hi = 1.0_f64;
        for _ in 0..24 {
            let mid = 0.5 * (lo + hi);
            let candidate = self.mix(goal, mid);
            if candidate.contrast_ratio(background) >= target {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        self.mix(goal, hi).with_alpha(self.a)
    }
}

/// Returns true if `name` is a valid color token identifier addressable from [`ColorExpr`].
#[must_use]
pub fn is_valid_color_token(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Parsed theme color expression with bounded nesting depth (max 16).
#[derive(Debug, Clone, PartialEq)]
pub enum ColorExpr {
    Literal(Rgba),
    Token(String),
    Alpha(Box<Self>, f64),
    Mix(Box<Self>, Box<Self>, f64),
    Lighten(Box<Self>, f64),
    Darken(Box<Self>, f64),
}

impl ColorExpr {
    pub const MAX_DEPTH: usize = 16;

    /// Parses hex literals, named tokens, or `alpha(c, a)`, `mix(a, b, t)`, `lighten(c, t)`, `darken(c, t)`.
    pub fn parse(raw: &str) -> Result<Self, ColorError> {
        Self::parse_depth(raw.trim(), 0)
    }

    fn parse_depth(s: &str, depth: usize) -> Result<Self, ColorError> {
        if depth > Self::MAX_DEPTH {
            return Err(ColorError::MaxDepthExceeded);
        }
        if s.is_empty() {
            return Err(ColorError::InvalidSyntax(s.to_owned()));
        }
        if s.starts_with('#') {
            return Ok(Self::Literal(Rgba::parse_hex(s)?));
        }
        if let Some((fn_name, rest)) = s.split_once('(') {
            let Some(inner) = rest.strip_suffix(')') else {
                return Err(ColorError::InvalidSyntax(s.to_owned()));
            };
            let args = split_top_level_args(inner)?;
            return match fn_name.trim() {
                "alpha" => {
                    let [c, f] = args.as_slice() else {
                        return Err(ColorError::InvalidSyntax(s.to_owned()));
                    };
                    let factor = parse_factor(f)?;
                    Ok(Self::Alpha(
                        Box::new(Self::parse_depth(c, depth + 1)?),
                        factor,
                    ))
                }
                "lighten" => {
                    let [c, f] = args.as_slice() else {
                        return Err(ColorError::InvalidSyntax(s.to_owned()));
                    };
                    let factor = parse_factor(f)?;
                    Ok(Self::Lighten(
                        Box::new(Self::parse_depth(c, depth + 1)?),
                        factor,
                    ))
                }
                "darken" => {
                    let [c, f] = args.as_slice() else {
                        return Err(ColorError::InvalidSyntax(s.to_owned()));
                    };
                    let factor = parse_factor(f)?;
                    Ok(Self::Darken(
                        Box::new(Self::parse_depth(c, depth + 1)?),
                        factor,
                    ))
                }
                "mix" => {
                    let [a, b, f] = args.as_slice() else {
                        return Err(ColorError::InvalidSyntax(s.to_owned()));
                    };
                    let factor = parse_factor(f)?;
                    Ok(Self::Mix(
                        Box::new(Self::parse_depth(a, depth + 1)?),
                        Box::new(Self::parse_depth(b, depth + 1)?),
                        factor,
                    ))
                }
                _ => Err(ColorError::InvalidSyntax(s.to_owned())),
            };
        }
        if !is_valid_color_token(s) {
            return Err(ColorError::InvalidSyntax(s.to_owned()));
        }
        Ok(Self::Token(s.to_owned()))
    }

    /// Evaluates the expression against a resolver callback.
    pub fn evaluate_with(
        &self,
        resolve: &mut impl FnMut(&str) -> Result<Rgba, ColorError>,
    ) -> Result<Rgba, ColorError> {
        match self {
            Self::Literal(c) => Ok(*c),
            Self::Token(name) => resolve(name),
            Self::Alpha(c, a) => Ok(c.evaluate_with(resolve)?.with_alpha(*a)),
            Self::Mix(a, b, t) => Ok(a.evaluate_with(resolve)?.mix(b.evaluate_with(resolve)?, *t)),
            Self::Lighten(c, t) => {
                let base = c.evaluate_with(resolve)?;
                Ok(base.mix(Rgba::WHITE, *t).with_alpha(base.a))
            }
            Self::Darken(c, t) => {
                let base = c.evaluate_with(resolve)?;
                Ok(base.mix(Rgba::BLACK, *t).with_alpha(base.a))
            }
        }
    }

    /// Evaluates the expression against a deterministic token map.
    pub fn evaluate(&self, tokens: &BTreeMap<String, Rgba>) -> Result<Rgba, ColorError> {
        self.evaluate_with(&mut |name| {
            tokens
                .get(name)
                .copied()
                .ok_or_else(|| ColorError::UnknownToken(name.to_owned()))
        })
    }
}

fn split_top_level_args(s: &str) -> Result<Vec<&str>, ColorError> {
    let mut args = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                if depth == 0 {
                    return Err(ColorError::InvalidSyntax(s.to_owned()));
                }
                depth -= 1;
            }
            ',' if depth == 0 => {
                args.push(s[start..idx].trim());
                start = idx + 1;
            }
            _ => {}
        }
    }
    if depth != 0 {
        return Err(ColorError::InvalidSyntax(s.to_owned()));
    }
    args.push(s[start..].trim());
    Ok(args)
}

fn parse_factor(raw: &str) -> Result<f64, ColorError> {
    let val: f64 = raw
        .parse()
        .map_err(|_| ColorError::InvalidFactor(raw.to_owned()))?;
    if !val.is_finite() || !(0.0..=1.0).contains(&val) {
        return Err(ColorError::InvalidFactor(raw.to_owned()));
    }
    Ok(val)
}

const fn clamp01(v: f64) -> f64 {
    if v.is_nan() || v <= 0.0 {
        0.0
    } else if v >= 1.0 {
        1.0
    } else {
        v
    }
}
