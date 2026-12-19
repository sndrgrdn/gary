//! Pure Rust Tinted Glass theme tokens derived from [`gary_config::Theme`].

use gary_config::Theme;
use gary_types::Rgba;
use rune::Color;

/// Derived Tinted Glass color palette for native Rune UI clients.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeTokens {
    /// Whether the base theme background is dark (`relative_luminance() < 0.45`).
    pub is_dark: bool,
    /// Opaque theme background color.
    pub bg: Color,
    /// Top stop of the surface tint gradient (surface opacity).
    pub surface_top: Color,
    /// Bottom stop of the surface tint gradient (surface opacity).
    pub surface_bottom: Color,
    /// Subtle hover fill for interactive controls.
    pub hover: Color,
    /// Pressed fill for interactive controls.
    pub press: Color,
    /// Selected row or pill fill.
    pub selected: Color,
    /// Selected row or pill fill while hovered.
    pub selected_hover: Color,
    /// Hairline divider and keycap border color.
    pub border_subtle: Color,
    /// Outer glass surface rim border color.
    pub border: Color,
    /// Primary foreground text and active icon color.
    pub fg: Color,
    /// Secondary foreground label and resting icon color.
    pub fg_secondary: Color,
    /// Muted foreground metadata, section label, and footer hint color.
    pub fg_muted: Color,
    /// Faint foreground disabled text color.
    pub fg_faint: Color,
    /// Theme accent color (used sparingly for active focus, progress, or live indicators).
    pub accent: Color,
    /// Semantic positive status color.
    pub good: Color,
    /// Semantic warning status color.
    pub warn: Color,
    /// Semantic error/critical status color.
    pub bad: Color,
    /// Slider and switch knob fill.
    pub thumb: Color,
}

impl ThemeTokens {
    /// Derives Tinted Glass tokens from a resolved [`Theme`].
    #[must_use]
    pub fn from_theme(theme: &Theme) -> Self {
        let pick = |keys: &[&str], fallback: Rgba| -> Rgba {
            for key in keys {
                if let Some(color) = theme.colors.get(*key) {
                    return *color;
                }
            }
            fallback
        };

        let bg_rgba = pick(&["background"], Rgba::from_u8(24, 22, 22, 255));
        let fg_rgba = pick(&["foreground"], Rgba::from_u8(218, 220, 224, 255));
        let accent_rgba = pick(&["accent"], fg_rgba);
        let good_rgba = pick(&["green", "good"], Rgba::from_u8(138, 154, 123, 255));
        let warn_rgba = pick(&["yellow", "warn"], Rgba::from_u8(196, 178, 138, 255));
        let bad_rgba = pick(&["red", "bad"], Rgba::from_u8(196, 116, 110, 255));

        let is_dark = bg_rgba.relative_luminance() < 0.45;
        let black = Rgba::from_u8(0, 0, 0, 255);
        let white = Rgba::from_u8(255, 255, 255, 255);

        let surface_top_rgba = if is_dark {
            mix_rgba(bg_rgba, fg_rgba, 0.075)
        } else {
            mix_rgba(bg_rgba, white, 0.55)
        };
        let surface_bottom_rgba = if is_dark {
            mix_rgba(bg_rgba, black, 0.10)
        } else {
            mix_rgba(bg_rgba, fg_rgba, 0.025)
        };

        Self {
            is_dark,
            bg: rgba_to_color(bg_rgba, 1.0),
            surface_top: rgba_to_color(surface_top_rgba, if is_dark { 0.96 } else { 0.98 }),
            surface_bottom: rgba_to_color(surface_bottom_rgba, if is_dark { 0.97 } else { 0.98 }),
            hover: rgba_to_color(fg_rgba, if is_dark { 0.075 } else { 0.055 }),
            press: rgba_to_color(fg_rgba, if is_dark { 0.125 } else { 0.10 }),
            selected: rgba_to_color(fg_rgba, if is_dark { 0.115 } else { 0.085 }),
            selected_hover: rgba_to_color(fg_rgba, if is_dark { 0.155 } else { 0.12 }),
            border_subtle: rgba_to_color(fg_rgba, if is_dark { 0.085 } else { 0.095 }),
            border: rgba_to_color(fg_rgba, if is_dark { 0.145 } else { 0.155 }),
            fg: rgba_to_color(fg_rgba, 0.96),
            fg_secondary: rgba_to_color(fg_rgba, 0.68),
            fg_muted: rgba_to_color(fg_rgba, 0.48),
            fg_faint: rgba_to_color(fg_rgba, 0.30),
            accent: rgba_to_color(accent_rgba, 1.0),
            good: rgba_to_color(good_rgba, 1.0),
            warn: rgba_to_color(warn_rgba, 1.0),
            bad: rgba_to_color(bad_rgba, 1.0),
            thumb: rgba_to_color(white, 0.98),
        }
    }

    /// Returns the top and bottom stops for a Tinted Glass surface wash
    /// (`0.76..0.82` dark, `0.82..0.88` light).
    #[must_use]
    pub fn glass_gradient(&self) -> (Color, Color) {
        let (top_alpha, bottom_alpha) = if self.is_dark {
            (0.76_f32, 0.82_f32)
        } else {
            (0.82_f32, 0.88_f32)
        };
        (
            self.surface_top.alpha(top_alpha),
            self.surface_bottom.alpha(bottom_alpha),
        )
    }
}

fn channel_u8(value: f64) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Converts a Gary [`Rgba`] color and alpha override into a Rune [`Color`] using sRGB 8-bit
/// channel quantization matching `@gary/theme.tokens()`.
#[must_use]
pub fn rgba_to_color(color: Rgba, alpha: f64) -> Color {
    Color::srgba_u8(
        channel_u8(color.r()),
        channel_u8(color.g()),
        channel_u8(color.b()),
        channel_u8(alpha),
    )
}

/// Linearly interpolates RGB channels between `a` and `b` in sRGB space (`t` clamped to `0..=1`).
#[must_use]
pub fn mix_rgba(a: Rgba, b: Rgba, t: f64) -> Rgba {
    let k = t.clamp(0.0, 1.0);
    let inv = 1.0 - k;
    Rgba::new(
        a.r() * inv + b.r() * k,
        a.g() * inv + b.g() * k,
        a.b() * inv + b.b() * k,
        1.0,
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use gary_config::{BarTheme, FontTheme, Palette, RadiusTheme, SpacingTheme};

    use super::*;

    fn theme_with_colors(entries: &[(&str, &str)]) -> Theme {
        let mut colors = BTreeMap::new();
        for (name, hex) in entries {
            colors.insert(
                (*name).to_owned(),
                Rgba::parse_hex(hex).expect("valid test hex"),
            );
        }
        Theme {
            colors,
            font: FontTheme::default(),
            spacing: SpacingTheme::default(),
            radius: RadiusTheme::default(),
            bar: BarTheme::default(),
        }
    }

    #[test]
    fn dark_theme_tokens_and_glass_gradient_alphas() {
        let theme = Theme::from_palette(&Palette::default());
        let tokens = ThemeTokens::from_theme(&theme);
        assert!(tokens.is_dark);
        let (top, bottom) = tokens.glass_gradient();
        assert!((top.a - 0.76).abs() < 1e-6);
        assert!((bottom.a - 0.82).abs() < 1e-6);
        assert!(tokens.fg.a > tokens.fg_secondary.a);
        assert!(tokens.fg_secondary.a > tokens.fg_muted.a);
        assert!(tokens.fg_muted.a > tokens.fg_faint.a);
    }

    #[test]
    fn light_theme_tokens_and_glass_gradient_alphas() {
        let theme = theme_with_colors(&[
            ("background", "#f5f4f0"),
            ("foreground", "#1c1b19"),
            ("accent", "#2b59c3"),
        ]);
        let tokens = ThemeTokens::from_theme(&theme);
        assert!(!tokens.is_dark);
        let (top, bottom) = tokens.glass_gradient();
        assert!((top.a - 0.82).abs() < 1e-6);
        assert!((bottom.a - 0.88).abs() < 1e-6);
        assert_eq!(
            tokens.bg,
            rgba_to_color(Rgba::from_u8(0xf5, 0xf4, 0xf0, 255), 1.0)
        );
        assert_eq!(
            tokens.accent,
            rgba_to_color(Rgba::from_u8(0x2b, 0x59, 0xc3, 255), 1.0)
        );
    }

    #[test]
    fn mix_rgba_clamps_and_interpolates() {
        let black = Rgba::from_u8(0, 0, 0, 255);
        let white = Rgba::from_u8(255, 255, 255, 255);
        let mid = mix_rgba(black, white, 0.5);
        assert!((mid.r() - 0.5).abs() < 1e-9);
        assert!((mid.g() - 0.5).abs() < 1e-9);
        assert!((mid.b() - 0.5).abs() < 1e-9);
        assert_eq!(mix_rgba(black, white, -1.0), black);
        assert_eq!(mix_rgba(black, white, 2.0), white);
    }
}
