//! Pure Rust Carbon Glass theme tokens derived from [`gary_config::Theme`] in OKLCH.

use gary_config::Theme;
use gary_types::Rgba;
use rune::Color;

/// Derived Carbon Glass color palette for native Rune UI clients.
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
    /// Raised surface fill for active segmented tabs and elevated buttons.
    pub surface_elevated: Color,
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
    /// High-contrast foreground color for text or icons drawn over `accent`.
    pub on_accent: Color,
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

/// Gaussian blur radius in points for the glassy Menu Bar `CABackdropLayer`.
pub const BAR_GLASS_BLUR: f32 = 18.0;
/// Saturation boost multiplier for the glassy Menu Bar `CABackdropLayer`.
pub const BAR_GLASS_SATURATION: f32 = 1.6;
/// Brightness multiplier for dark-theme glassy Menu Bar `CABackdropLayer`.
pub const BAR_DARK_BRIGHTNESS: f32 = 0.54;
/// Brightness multiplier for light-theme glassy Menu Bar `CABackdropLayer` (`+ BAR_LIGHT_LIFT == 1.0`).
pub const BAR_LIGHT_BRIGHTNESS: f32 = 0.54;
/// Additive sRGB floor lift for light-theme glassy Menu Bar `CABackdropLayer`.
pub const BAR_LIGHT_LIFT: f32 = 0.46;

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

        let bg_rgba = pick(&["background"], Rgba::from_u8(0x0a, 0x0a, 0x0a, 255));
        let fg_rgba = pick(&["foreground"], Rgba::from_u8(0xed, 0xec, 0xe7, 255));
        let accent_rgba = pick(&["accent"], Rgba::from_u8(0xdc, 0x1f, 0x3a, 255));
        let is_dark = bg_rgba.relative_luminance() < 0.45;
        let (good_default, warn_default, bad_default) = if is_dark {
            (
                Rgba::from_u8(0x8a, 0x9a, 0x7b, 255),
                Rgba::from_u8(0xc4, 0xb2, 0x8a, 255),
                Rgba::from_u8(0xff, 0x40, 0x57, 255),
            )
        } else {
            (
                Rgba::from_u8(0x2f, 0x6f, 0x46, 255),
                Rgba::from_u8(0x8f, 0x5b, 0x12, 255),
                Rgba::from_u8(0xc4, 0x1e, 0x35, 255),
            )
        };
        let white = Rgba::WHITE;
        let near_black = Rgba::from_u8(0x10, 0x11, 0x14, 255);

        let surface_top_rgba = if is_dark {
            oklch_step(bg_rgba, 0.045, 0.85)
        } else {
            oklch_step(bg_rgba, 0.035, 0.55)
        };
        let surface_bottom_rgba = if is_dark {
            oklch_step(bg_rgba, 0.012, 0.90)
        } else {
            oklch_step(bg_rgba, 0.005, 0.65)
        };
        let surface_elevated_rgba = if is_dark {
            oklch_step(bg_rgba, 0.145, 0.75)
        } else {
            white
        };
        let on_accent_rgba =
            if white.contrast_ratio(accent_rgba) >= near_black.contrast_ratio(accent_rgba) {
                white
            } else {
                near_black
            };

        let good_rgba = ensure_alpha_contrast(
            pick(&["green", "good"], good_default),
            1.0,
            surface_top_rgba,
            surface_bottom_rgba,
            AA_CONTRAST_TARGET,
        )
        .0;
        let warn_rgba = ensure_alpha_contrast(
            pick(&["yellow", "warn"], warn_default),
            1.0,
            surface_top_rgba,
            surface_bottom_rgba,
            AA_CONTRAST_TARGET,
        )
        .0;
        let bad_rgba = ensure_alpha_contrast(
            pick(&["red", "bad"], bad_default),
            1.0,
            surface_top_rgba,
            surface_bottom_rgba,
            AA_CONTRAST_TARGET,
        )
        .0;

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

        Self {
            is_dark,
            bg: rgba_to_color(bg_rgba, 1.0),
            surface_top: rgba_to_color(surface_top_rgba, if is_dark { 0.96 } else { 0.98 }),
            surface_bottom: rgba_to_color(surface_bottom_rgba, if is_dark { 0.97 } else { 0.98 }),
            surface_elevated: rgba_to_color(
                surface_elevated_rgba,
                if is_dark { 0.94 } else { 0.98 },
            ),
            hover: rgba_to_color(fg_rgba, if is_dark { 0.058 } else { 0.048 }),
            press: rgba_to_color(fg_rgba, if is_dark { 0.098 } else { 0.085 }),
            selected: rgba_to_color(fg_rgba, if is_dark { 0.090 } else { 0.078 }),
            selected_hover: rgba_to_color(fg_rgba, if is_dark { 0.130 } else { 0.115 }),
            border_subtle: rgba_to_color(fg_rgba, if is_dark { 0.055 } else { 0.065 }),
            border: rgba_to_color(fg_rgba, if is_dark { 0.095 } else { 0.105 }),
            fg: rgba_to_color(fg_rgb, fg_a),
            fg_secondary: rgba_to_color(fg_sec_rgb, fg_sec_a),
            fg_muted: rgba_to_color(fg_muted_rgb, fg_muted_a),
            fg_faint: rgba_to_color(fg_rgba, if is_dark { 0.34 } else { 0.36 }),
            accent: rgba_to_color(accent_rgba, 1.0),
            on_accent: rgba_to_color(on_accent_rgba, 1.0),
            good: rgba_to_color(good_rgba, 1.0),
            warn: rgba_to_color(warn_rgba, 1.0),
            bad: rgba_to_color(bad_rgba, 1.0),
            thumb: rgba_to_color(white, 0.98),
        }
    }

    /// Returns the top and bottom stops for a Carbon Glass surface wash
    /// (`0.84..0.90` dark, `0.88..0.94` light).
    #[must_use]
    pub fn glass_gradient(&self) -> (Color, Color) {
        let (top_alpha, bottom_alpha) = if self.is_dark {
            (0.84_f32, 0.90_f32)
        } else {
            (0.88_f32, 0.94_f32)
        };
        (
            self.surface_top.alpha(top_alpha),
            self.surface_bottom.alpha(bottom_alpha),
        )
    }

    /// Derives contrast-guaranteed tokens for the Menu Bar, tightening foreground and status
    /// colors against the worst-case `CABackdropLayer` + `bar.tint` luminance bounds when
    /// `BarBackground::Glassy` is active.
    #[must_use]
    pub fn for_bar(theme: &Theme) -> Self {
        let mut tokens = Self::from_theme(theme);
        if !matches!(theme.bar.background, gary_types::BarBackground::Glassy) {
            return tokens;
        }
        let pick = |keys: &[&str], fallback: Rgba| -> Rgba {
            for key in keys {
                if let Some(color) = theme.colors.get(*key) {
                    return *color;
                }
            }
            fallback
        };
        let bg_rgba = pick(&["background"], Rgba::from_u8(0x0a, 0x0a, 0x0a, 255));
        let fg_rgba = pick(&["foreground"], Rgba::from_u8(0xed, 0xec, 0xe7, 255));
        let is_dark = bg_rgba.relative_luminance() < 0.45;
        let tint_alpha = theme.bar.glassy_alpha.clamp(0.0, 0.35);

        let (bar_worst, bar_best) = if is_dark {
            let ceil = Rgba::new(0.28, 0.28, 0.28, 1.0);
            (
                linear_mix_rgba(ceil, bg_rgba, tint_alpha),
                linear_mix_rgba(Rgba::BLACK, bg_rgba, tint_alpha),
            )
        } else {
            let lift = f64::from(BAR_LIGHT_LIFT);
            let floor = Rgba::new(lift, lift, lift, 1.0);
            (
                linear_mix_rgba(floor, bg_rgba, tint_alpha),
                linear_mix_rgba(Rgba::WHITE, bg_rgba, tint_alpha),
            )
        };

        let (fg_target, fg_alpha, sec_target, sec_alpha, mut_target, mut_alpha) = if is_dark {
            (5.2, 0.98, 4.8, 0.86, AA_CONTRAST_TARGET, 0.76)
        } else {
            (5.6, 0.98, 5.0, 0.92, AA_CONTRAST_TARGET, 0.86)
        };
        let (fg_rgb, fg_a) =
            ensure_alpha_contrast(fg_rgba, fg_alpha, bar_worst, bar_best, fg_target);
        let (sec_rgb, sec_a) =
            ensure_alpha_contrast(fg_rgba, sec_alpha, bar_worst, bar_best, sec_target);
        let (mut_rgb, mut_a) =
            ensure_alpha_contrast(fg_rgba, mut_alpha, bar_worst, bar_best, mut_target);

        let (good_default, warn_default, bad_default) = if is_dark {
            (
                Rgba::from_u8(0x8a, 0x9a, 0x7b, 255),
                Rgba::from_u8(0xc4, 0xb2, 0x8a, 255),
                Rgba::from_u8(0xff, 0x40, 0x57, 255),
            )
        } else {
            (
                Rgba::from_u8(0x2f, 0x6f, 0x46, 255),
                Rgba::from_u8(0x8f, 0x5b, 0x12, 255),
                Rgba::from_u8(0xc4, 0x1e, 0x35, 255),
            )
        };
        let good_rgba = ensure_alpha_contrast(
            pick(&["green", "good"], good_default),
            1.0,
            bar_worst,
            bar_best,
            AA_CONTRAST_TARGET,
        )
        .0;
        let warn_rgba = ensure_alpha_contrast(
            pick(&["yellow", "warn"], warn_default),
            1.0,
            bar_worst,
            bar_best,
            AA_CONTRAST_TARGET,
        )
        .0;
        let bad_rgba = ensure_alpha_contrast(
            pick(&["red", "bad"], bad_default),
            1.0,
            bar_worst,
            bar_best,
            AA_CONTRAST_TARGET,
        )
        .0;

        tokens.fg = rgba_to_color(fg_rgb, fg_a);
        tokens.fg_secondary = rgba_to_color(sec_rgb, sec_a);
        tokens.fg_muted = rgba_to_color(mut_rgb, mut_a);
        tokens.good = rgba_to_color(good_rgba, 1.0);
        tokens.warn = rgba_to_color(warn_rgba, 1.0);
        tokens.bad = rgba_to_color(bad_rgba, 1.0);
        if !is_dark {
            tokens.hover = rgba_to_color(fg_rgb, 0.085);
            tokens.press = rgba_to_color(fg_rgb, 0.14);
            tokens.selected = rgba_to_color(fg_rgb, 0.135);
            tokens.selected_hover = rgba_to_color(fg_rgb, 0.18);
        }
        tokens
    }
}

fn linear_mix_rgba(a: Rgba, b: Rgba, t: f64) -> Rgba {
    let k = t.clamp(0.0, 1.0);
    let inv = 1.0 - k;
    Rgba::new(
        linear_to_srgb_channel(
            srgb_to_linear_channel(a.r()) * inv + srgb_to_linear_channel(b.r()) * k,
        ),
        linear_to_srgb_channel(
            srgb_to_linear_channel(a.g()) * inv + srgb_to_linear_channel(b.g()) * k,
        ),
        linear_to_srgb_channel(
            srgb_to_linear_channel(a.b()) * inv + srgb_to_linear_channel(b.b()) * k,
        ),
        1.0,
    )
}

fn channel_u8(value: f64) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn rgba_to_color(color: Rgba, alpha: f64) -> Color {
    Color::srgba_u8(
        channel_u8(color.r()),
        channel_u8(color.g()),
        channel_u8(color.b()),
        channel_u8(alpha),
    )
}

fn mix_rgba(a: Rgba, b: Rgba, t: f64) -> Rgba {
    let k = t.clamp(0.0, 1.0);
    let inv = 1.0 - k;
    Rgba::new(
        a.r() * inv + b.r() * k,
        a.g() * inv + b.g() * k,
        a.b() * inv + b.b() * k,
        1.0,
    )
}

fn srgb_to_oklch(color: Rgba) -> (f64, f64, f64) {
    let r = srgb_to_linear_channel(color.r());
    let g = srgb_to_linear_channel(color.g());
    let b = srgb_to_linear_channel(color.b());

    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();

    let ok_l = 0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s;
    let ok_a = 1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s;
    let ok_b = 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s;

    let c = ok_a.hypot(ok_b);
    let h = ok_b.atan2(ok_a);
    (ok_l, c, h)
}

fn oklch_to_linear_rgb(ok_l: f64, c: f64, h: f64) -> (f64, f64, f64) {
    let ok_a = c * h.cos();
    let ok_b = c * h.sin();

    let l_ = ok_l + 0.396_337_777_4 * ok_a + 0.215_803_757_3 * ok_b;
    let m_ = ok_l - 0.105_561_345_8 * ok_a - 0.063_854_172_8 * ok_b;
    let s_ = ok_l - 0.089_484_177_5 * ok_a - 1.291_485_548_0 * ok_b;

    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;

    let r = 4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s;
    let g = -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s;
    let b = -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s;
    (r, g, b)
}

fn in_unit_gamut(r: f64, g: f64, b: f64) -> bool {
    (0.0..=1.0).contains(&r) && (0.0..=1.0).contains(&g) && (0.0..=1.0).contains(&b)
}

fn oklch_to_srgb(ok_l: f64, c: f64, h: f64) -> Rgba {
    let l = ok_l.clamp(0.0, 1.0);
    if l <= 0.0 {
        return Rgba::BLACK;
    }
    if l >= 1.0 {
        return Rgba::WHITE;
    }
    let chroma = c.max(0.0);
    let (mut r, mut g, mut b) = oklch_to_linear_rgb(l, chroma, h);
    if !in_unit_gamut(r, g, b) {
        let mut lo = 0.0_f64;
        let mut hi = chroma;
        for _ in 0..16 {
            let mid = 0.5 * (lo + hi);
            let (mr, mg, mb) = oklch_to_linear_rgb(l, mid, h);
            if in_unit_gamut(mr, mg, mb) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        (r, g, b) = oklch_to_linear_rgb(l, lo, h);
    }
    Rgba::new(
        linear_to_srgb_channel(r),
        linear_to_srgb_channel(g),
        linear_to_srgb_channel(b),
        1.0,
    )
}

/// Shifts a color's perceptual OKLCH lightness by `delta_l` while scaling chroma by
/// `chroma_scale`, gamut-mapping chroma down before sRGB conversion so hue stays stable.
fn oklch_step(color: Rgba, delta_l: f64, chroma_scale: f64) -> Rgba {
    let (l, c, h) = srgb_to_oklch(color);
    oklch_to_srgb((l + delta_l).clamp(0.0, 1.0), c * chroma_scale.max(0.0), h)
}

#[cfg(test)]
mod tests {
    use gary_config::Palette;
    use tear_pbt::prelude::*;

    use super::*;

    fn color_to_rgba(color: Color) -> Rgba {
        Rgba::new(
            linear_to_srgb_channel(f64::from(color.r)),
            linear_to_srgb_channel(f64::from(color.g)),
            linear_to_srgb_channel(f64::from(color.b)),
            1.0,
        )
    }

    fn rgb_gen() -> Gen<Rgba> {
        gens::tuple((
            gens::u8_range(0..=255),
            gens::u8_range(0..=255),
            gens::u8_range(0..=255),
        ))
        .map(|(r, g, b)| Rgba::from_u8(r, g, b, 255))
    }

    #[tear_pbt::test]
    fn oklch_surface_derivation_preserves_contrast_and_gradient_order() {
        property(
            gens::tuple((rgb_gen(), rgb_gen(), rgb_gen())),
            |_cx, (bg, fg, accent)| {
                let raw = format!(
                    "background = \"{}\"\nforeground = \"{}\"\naccent = \"{}\"\n",
                    bg.to_hex(),
                    fg.to_hex(),
                    accent.to_hex(),
                );
                let palette = Palette::parse_toml(&raw).unwrap_or_default();
                let theme = Theme::from_palette(&palette);
                let tokens = ThemeTokens::from_theme(&theme);

                let top = color_to_rgba(tokens.surface_top);
                let bottom = color_to_rgba(tokens.surface_bottom);
                prop_assert!(top.relative_luminance() + 0.01 >= bottom.relative_luminance());

                let max_possible = effective_alpha_contrast(Rgba::WHITE, top, 1.0)
                    .min(effective_alpha_contrast(Rgba::WHITE, bottom, 1.0))
                    .max(
                        effective_alpha_contrast(Rgba::BLACK, top, 1.0)
                            .min(effective_alpha_contrast(Rgba::BLACK, bottom, 1.0)),
                    );
                if max_possible >= AA_CONTRAST_TARGET {
                    let fg_contrast = effective_alpha_contrast(
                        color_to_rgba(tokens.fg),
                        top,
                        f64::from(tokens.fg.a),
                    )
                    .min(effective_alpha_contrast(
                        color_to_rgba(tokens.fg),
                        bottom,
                        f64::from(tokens.fg.a),
                    ));
                    prop_assert!(
                        fg_contrast >= 4.45,
                        "expected fg contrast >= 4.45 when achievable ({max_possible}), got {fg_contrast}"
                    );
                }

                let accent_c = color_to_rgba(tokens.accent);
                let on_accent_c = color_to_rgba(tokens.on_accent);
                let on_accent_ratio = on_accent_c.contrast_ratio(accent_c);
                let alt_ratio = if tokens.on_accent.r > 0.5 {
                    Rgba::from_u8(0x10, 0x11, 0x14, 255).contrast_ratio(accent_c)
                } else {
                    Rgba::WHITE.contrast_ratio(accent_c)
                };
                prop_assert!(on_accent_ratio + 0.05 >= alt_ratio);
            },
        )
        .check();
    }
}
