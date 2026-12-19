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

/// Minimum contrast target used when adjusting token colors so 8-bit sRGB quantization stays
/// strictly above WCAG 2.1 AA (`4.5:1`).
const AA_CONTRAST_TARGET: f64 = 4.6;

fn srgb_to_linear_channel(c: f64) -> f64 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb_channel(c: f64) -> f64 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn effective_alpha_contrast(fg: Rgba, surface: Rgba, alpha: f64) -> f64 {
    let srgb_blended = mix_rgba(surface, fg, alpha);
    let srgb_ratio = srgb_blended.contrast_ratio(surface);

    // Rune composites straight alpha in linear light; verify both sRGB and linear blending.
    let inv = 1.0 - alpha;
    let linear_blended = Rgba::new(
        linear_to_srgb_channel(
            srgb_to_linear_channel(surface.r()) * inv + srgb_to_linear_channel(fg.r()) * alpha,
        ),
        linear_to_srgb_channel(
            srgb_to_linear_channel(surface.g()) * inv + srgb_to_linear_channel(fg.g()) * alpha,
        ),
        linear_to_srgb_channel(
            srgb_to_linear_channel(surface.b()) * inv + srgb_to_linear_channel(fg.b()) * alpha,
        ),
        1.0,
    );
    let linear_ratio = linear_blended.contrast_ratio(surface);
    srgb_ratio.min(linear_ratio)
}

/// Ensures `fg` composited at `alpha` over both surface gradient stops meets `target` contrast
/// under both sRGB and linear-light alpha blending. Nudges `fg` RGB toward white or black first
/// so the descending alpha hierarchy stays intact, raising `alpha` only when pure white/black at
/// `alpha` cannot reach `target`.
fn ensure_alpha_contrast(
    fg: Rgba,
    alpha: f64,
    surface_top: Rgba,
    surface_bottom: Rgba,
    target: f64,
) -> (Rgba, f64) {
    let worst_contrast = |color: Rgba, a: f64| {
        effective_alpha_contrast(color, surface_top, a).min(effective_alpha_contrast(
            color,
            surface_bottom,
            a,
        ))
    };
    if worst_contrast(fg, alpha) >= target {
        return (fg, alpha);
    }
    let goal = if worst_contrast(Rgba::WHITE, 1.0) >= worst_contrast(Rgba::BLACK, 1.0) {
        Rgba::WHITE
    } else {
        Rgba::BLACK
    };
    if worst_contrast(goal, alpha) >= target {
        let mut lo = 0.0_f64;
        let mut hi = 1.0_f64;
        for _ in 0..24 {
            let mid = 0.5 * (lo + hi);
            let candidate = mix_rgba(fg, goal, mid);
            if worst_contrast(candidate, alpha) >= target {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        return (mix_rgba(fg, goal, hi), alpha);
    }
    let mut lo = alpha.clamp(0.0, 1.0);
    let mut hi = 1.0_f64;
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        if worst_contrast(goal, mid) >= target {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    (goal, hi)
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
        let is_dark = bg_rgba.relative_luminance() < 0.45;
        let (good_default, warn_default, bad_default) = if is_dark {
            (
                Rgba::from_u8(138, 154, 123, 255),
                Rgba::from_u8(196, 178, 138, 255),
                Rgba::from_u8(196, 116, 110, 255),
            )
        } else {
            (
                Rgba::from_u8(0x2e, 0x7d, 0x32, 255),
                Rgba::from_u8(0x9a, 0x5b, 0x00, 255),
                Rgba::from_u8(0xb7, 0x1c, 0x1c, 255),
            )
        };
        let mut good_rgba = pick(&["green", "good"], good_default);
        let mut warn_rgba = pick(&["yellow", "warn"], warn_default);
        let mut bad_rgba = pick(&["red", "bad"], bad_default);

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

        let (fg_rgb, fg_a) = ensure_alpha_contrast(
            fg_rgba,
            0.96,
            surface_top_rgba,
            surface_bottom_rgba,
            AA_CONTRAST_TARGET,
        );
        let (sec_seed, sec_alpha) = if is_dark {
            (fg_rgba, 0.78)
        } else {
            (mix_rgba(fg_rgba, surface_bottom_rgba, 0.14), 0.92)
        };
        let (fg_sec_rgb, fg_sec_a) = ensure_alpha_contrast(
            sec_seed,
            sec_alpha,
            surface_top_rgba,
            surface_bottom_rgba,
            AA_CONTRAST_TARGET,
        );
        let (muted_seed, muted_alpha) = if is_dark {
            (fg_rgba, 0.66)
        } else {
            (mix_rgba(fg_rgba, surface_bottom_rgba, 0.22), 0.88)
        };
        let (fg_muted_rgb, fg_muted_a) = ensure_alpha_contrast(
            muted_seed,
            muted_alpha,
            surface_top_rgba,
            surface_bottom_rgba,
            AA_CONTRAST_TARGET,
        );

        if !is_dark {
            let worst_light_surface = if surface_top_rgba.relative_luminance()
                <= surface_bottom_rgba.relative_luminance()
            {
                surface_top_rgba
            } else {
                surface_bottom_rgba
            };
            good_rgba = good_rgba.ensure_contrast(worst_light_surface, AA_CONTRAST_TARGET);
            warn_rgba = warn_rgba.ensure_contrast(worst_light_surface, AA_CONTRAST_TARGET);
            bad_rgba = bad_rgba.ensure_contrast(worst_light_surface, AA_CONTRAST_TARGET);
        }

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
            fg: rgba_to_color(fg_rgb, fg_a),
            fg_secondary: rgba_to_color(fg_sec_rgb, fg_sec_a),
            fg_muted: rgba_to_color(fg_muted_rgb, fg_muted_a),
            fg_faint: rgba_to_color(fg_rgba, if is_dark { 0.34 } else { 0.36 }),
            accent: rgba_to_color(accent_rgba, 1.0),
            good: rgba_to_color(good_rgba, 1.0),
            warn: rgba_to_color(warn_rgba, 1.0),
            bad: rgba_to_color(bad_rgba, 1.0),
            thumb: rgba_to_color(white, 0.98),
        }
    }

    /// Returns the top and bottom stops for a Tinted Glass surface wash
    /// (`0.72..0.78` dark matching `DESIGN.md`, `0.82..0.88` light for contrast on bright backdrops).
    #[must_use]
    pub fn glass_gradient(&self) -> (Color, Color) {
        let (top_alpha, bottom_alpha) = if self.is_dark {
            (0.72_f32, 0.78_f32)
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
        assert!((top.a - 0.72).abs() < 1e-6);
        assert!((bottom.a - 0.78).abs() < 1e-6);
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

    fn color_to_rgba(color: Color) -> Rgba {
        Rgba::new(
            linear_to_srgb_channel(f64::from(color.r)),
            linear_to_srgb_channel(f64::from(color.g)),
            linear_to_srgb_channel(f64::from(color.b)),
            f64::from(color.a),
        )
    }

    fn composited_contrast(fg: Color, surface: Color) -> f64 {
        let bg = color_to_rgba(surface);
        let blended = mix_rgba(bg, color_to_rgba(fg), f64::from(fg.a));
        blended.contrast_ratio(bg)
    }

    fn linear_composited_contrast(fg: Color, surface: Color) -> f64 {
        let a = f64::from(fg.a);
        let inv = 1.0 - a;
        let bg = color_to_rgba(surface);
        let blended = Rgba::new(
            linear_to_srgb_channel(f64::from(surface.r) * inv + f64::from(fg.r) * a),
            linear_to_srgb_channel(f64::from(surface.g) * inv + f64::from(fg.g) * a),
            linear_to_srgb_channel(f64::from(surface.b) * inv + f64::from(fg.b) * a),
            1.0,
        );
        blended.contrast_ratio(bg)
    }

    #[test]
    fn text_tokens_meet_wcag_aa_across_dark_and_light_palettes() {
        let palettes = [
            ("default-dark", theme_with_colors(&[])),
            ("builtin-dark", Theme::from_palette(&Palette::default())),
            (
                "tokyo-night",
                theme_with_colors(&[
                    ("background", "#1a1b26"),
                    ("foreground", "#c0caf5"),
                    ("green", "#9ece6a"),
                    ("yellow", "#e0af68"),
                    ("red", "#f7768e"),
                ]),
            ),
            (
                "catppuccin-mocha",
                theme_with_colors(&[
                    ("background", "#1e1e2e"),
                    ("foreground", "#cdd6f4"),
                    ("green", "#a6e3a1"),
                    ("yellow", "#f9e2af"),
                    ("red", "#f38ba8"),
                ]),
            ),
            (
                "rose-pine",
                theme_with_colors(&[
                    ("background", "#191724"),
                    ("foreground", "#e0def4"),
                    ("green", "#9ccfd8"),
                    ("yellow", "#f6c177"),
                    ("red", "#eb6f92"),
                ]),
            ),
            (
                "nord",
                theme_with_colors(&[
                    ("background", "#2e3440"),
                    ("foreground", "#eceff4"),
                    ("green", "#a3be8c"),
                    ("yellow", "#ebcb8b"),
                    ("red", "#bf616a"),
                ]),
            ),
            (
                "gruvbox-dark",
                theme_with_colors(&[
                    ("background", "#282828"),
                    ("foreground", "#ebdbb2"),
                    ("green", "#b8bb26"),
                    ("yellow", "#fabd2f"),
                    ("red", "#fb4934"),
                ]),
            ),
            (
                "paper-light",
                theme_with_colors(&[
                    ("background", "#f5f4f0"),
                    ("foreground", "#1c1b19"),
                    ("green", "#2e7d32"),
                    ("yellow", "#b26a00"),
                    ("red", "#c62828"),
                ]),
            ),
            (
                "catppuccin-latte",
                theme_with_colors(&[
                    ("background", "#eff1f5"),
                    ("foreground", "#4c4f69"),
                    ("green", "#40a02b"),
                    ("yellow", "#df8e1d"),
                    ("red", "#d20f39"),
                ]),
            ),
            (
                "light-fallback-semantics",
                theme_with_colors(&[("background", "#f5f4f0"), ("foreground", "#1c1b19")]),
            ),
            (
                "light-pastel-semantics",
                theme_with_colors(&[
                    ("background", "#f5f4f0"),
                    ("foreground", "#1c1b19"),
                    ("green", "#9ece6a"),
                    ("yellow", "#e0af68"),
                    ("red", "#f7768e"),
                ]),
            ),
            (
                "mid-tone",
                theme_with_colors(&[("background", "#989898"), ("foreground", "#c8c8c8")]),
            ),
        ];

        for (name, theme) in palettes {
            let tokens = ThemeTokens::from_theme(&theme);
            for (surface_name, surface) in [
                ("surface_top", tokens.surface_top),
                ("surface_bottom", tokens.surface_bottom),
            ] {
                for (token_name, color) in [
                    ("fg", tokens.fg),
                    ("fg_secondary", tokens.fg_secondary),
                    ("fg_muted", tokens.fg_muted),
                ] {
                    let ratio = composited_contrast(color, surface);
                    assert!(
                        ratio >= 4.5,
                        "{name} {token_name} on {surface_name}: sRGB contrast {ratio:.2} < 4.5"
                    );
                    let linear_ratio = linear_composited_contrast(color, surface);
                    assert!(
                        linear_ratio >= 4.5,
                        "{name} {token_name} on {surface_name}: linear contrast {linear_ratio:.2} < 4.5"
                    );
                }
                if !tokens.is_dark {
                    for (token_name, color) in [
                        ("good", tokens.good),
                        ("warn", tokens.warn),
                        ("bad", tokens.bad),
                    ] {
                        let ratio = composited_contrast(color, surface);
                        assert!(
                            ratio >= 4.5,
                            "{name} semantic {token_name} on {surface_name}: contrast {ratio:.2} < 4.5"
                        );
                    }
                }
            }
            if name == "mid-tone" {
                // On a mid-tone surface where both secondary and muted must raise alpha to the
                // pure-black contrast floor (~0.94), equality is forced to preserve WCAG AA.
                assert!(
                    tokens.fg.a >= tokens.fg_secondary.a,
                    "{name}: fg.a must be at least fg_secondary.a"
                );
                assert!(
                    tokens.fg_secondary.a >= tokens.fg_muted.a,
                    "{name}: fg_secondary.a must be at least fg_muted.a"
                );
            } else {
                assert!(
                    tokens.fg.a > tokens.fg_secondary.a,
                    "{name}: fg.a must exceed fg_secondary.a"
                );
                assert!(
                    tokens.fg_secondary.a > tokens.fg_muted.a,
                    "{name}: fg_secondary.a must exceed fg_muted.a"
                );
            }
            assert!(
                tokens.fg_muted.a > tokens.fg_faint.a,
                "{name}: fg_muted.a must exceed fg_faint.a"
            );
        }
    }
}
