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
        let bg_rgba = pick(&["background"], Rgba::from_u8(24, 22, 22, 255));
        let fg_rgba = pick(&["foreground"], Rgba::from_u8(218, 220, 224, 255));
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
