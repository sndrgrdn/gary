//! Hermetic Tear checks for Glassy Menu Bar contrast and `glassyAlpha` handling across theme
//! families.

use std::fs;
use std::path::Path;

use gary_config::{Palette, Theme};
use gary_theme::{ExternalTargetPaths, NamedPalette, try_render_target_writes};
use gary_types::{BarBackground, Rgba};
use gary_ui::{BAR_LIGHT_LIFT, ThemeTokens};
use rune::Color;
use tear_host::Failure;

const PRISTINE_CHECK_PALETTES: [(&str, &str, &str); 32] = [
    ("ayu-light-v2", "#fafafa", "#475764"),
    ("catppuccin-latte-v2", "#eff1f5", "#4c4f69"),
    ("dayfox-v2", "#f6f2ee", "#3d2b5a"),
    ("ethereal-light-v2", "#fcf7f2", "#212646"),
    ("everforest-light-v2", "#fdf6e3", "#405258"),
    ("flexoki-v2", "#fffcf0", "#100f0f"),
    ("github-light-v2", "#ffffff", "#1f2328"),
    ("gruvbox-light-v2", "#fbf1c7", "#3c3836"),
    ("kanagawa-lotus-v2", "#f1e9d2", "#4b4b59"),
    ("light-owl-v2", "#fbfbfb", "#403f53"),
    ("material-lighter-v2", "#fafafa", "#44545c"),
    ("one-light-v2", "#fafafa", "#383a42"),
    ("papercolor-light-v2", "#eeeeee", "#444444"),
    ("rose-pine-dawn-v2", "#faf4ed", "#534e73"),
    ("solarized-light-v2", "#fdf6e3", "#405662"),
    ("tokyo-night-day-v2", "#e1e2e7", "#34446b"),
    ("white-v2", "#ffffff", "#000000"),
    ("amber-console-v2", "#100600", "#ff6c0a"),
    ("ayu-dark-v2", "#0b0e14", "#bfbdb6"),
    ("catppuccin-v2", "#1e1e2e", "#cdd6f4"),
    ("darcula-v2", "#2b2b2b", "#acb9c8"),
    ("dracula-v2", "#282a36", "#f8f8f2"),
    ("everforest-v2", "#2d353b", "#d3c6aa"),
    ("evergreen-dark-v2", "#101913", "#a1af9c"),
    ("gruvbox-v2", "#282828", "#d4be98"),
    ("kanagawa-dragon-v2", "#181616", "#c5c9c5"),
    ("nord-v2", "#2e3440", "#e5e9f0"),
    ("one-dark-v2", "#282c34", "#b3b9c5"),
    ("solarized-v2", "#002b36", "#a9b4b4"),
    ("tokyo-night-v3", "#1a1b26", "#a9b1d6"),
    ("vantablack-v2", "#000000", "#ffffff"),
    ("zenburn-v2", "#3f3f3f", "#dcdccc"),
];

fn srgb_to_lin(c: f64) -> f64 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn lin_to_srgb(c: f64) -> f64 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn lin_lum(rgb: [f64; 3]) -> f64 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

fn contrast_ratio(a: f64, b: f64) -> f64 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn effective_contrast(token: Color, bg_lin: [f64; 3]) -> f64 {
    let a = f64::from(token.a.clamp(0.0, 1.0));
    let inv = 1.0 - a;
    let lin_comp = [
        bg_lin[0] * inv + f64::from(token.r.clamp(0.0, 1.0)) * a,
        bg_lin[1] * inv + f64::from(token.g.clamp(0.0, 1.0)) * a,
        bg_lin[2] * inv + f64::from(token.b.clamp(0.0, 1.0)) * a,
    ];
    let bg_srgb = bg_lin.map(lin_to_srgb);
    let fg_srgb = [
        lin_to_srgb(f64::from(token.r.clamp(0.0, 1.0))),
        lin_to_srgb(f64::from(token.g.clamp(0.0, 1.0))),
        lin_to_srgb(f64::from(token.b.clamp(0.0, 1.0))),
    ];
    let srgb_comp = [
        srgb_to_lin(bg_srgb[0] * inv + fg_srgb[0] * a),
        srgb_to_lin(bg_srgb[1] * inv + fg_srgb[1] * a),
        srgb_to_lin(bg_srgb[2] * inv + fg_srgb[2] * a),
    ];
    let bl = lin_lum(bg_lin);
    contrast_ratio(lin_lum(lin_comp), bl).min(contrast_ratio(lin_lum(srgb_comp), bl))
}

pub(super) fn verify_all_themes_glassy_bar(
    root: &Path,
    tokyo: &NamedPalette,
) -> Result<(), Failure> {
    let dark_ceil = [0.28_f64, 0.28, 0.28].map(srgb_to_lin);
    let lift = f64::from(BAR_LIGHT_LIFT);
    let light_floor = [lift, lift, lift].map(srgb_to_lin);

    for (name, bg_hex, fg_hex) in PRISTINE_CHECK_PALETTES {
        let bg = Rgba::parse_hex(bg_hex)
            .map_err(|e| Failure::assert("bad-palette-bg", format!("{name}: {e}")))?;
        let fg = Rgba::parse_hex(fg_hex)
            .map_err(|e| Failure::assert("bad-palette-fg", format!("{name}: {e}")))?;
        let is_dark = bg.relative_luminance() < 0.45;
        let bg_lin = [
            srgb_to_lin(bg.r()),
            srgb_to_lin(bg.g()),
            srgb_to_lin(bg.b()),
        ];
        let worst_base = if is_dark { dark_ceil } else { light_floor };

        for alpha in [0.0_f64, 0.14, 0.28, 0.35] {
            let mut theme = Theme::from_palette(&Palette::default());
            theme.colors.insert("background".to_owned(), bg);
            theme.colors.insert("foreground".to_owned(), fg);
            theme.bar.background = BarBackground::Glassy;
            theme.bar.glassy_alpha = alpha;
            theme.check_invariants().map_err(|e| {
                Failure::assert("bar-glass-invariant", format!("{name}@{alpha}: {e}"))
            })?;

            let tokens = ThemeTokens::for_bar(&theme);
            if tokens.is_dark != is_dark {
                return Err(Failure::assert(
                    "bar-glass-mode-mismatch",
                    format!("{name}: expected is_dark={is_dark}, got {}", tokens.is_dark),
                ));
            }

            let inv_a = 1.0 - alpha;
            let bar_worst_lin = [
                worst_base[0] * inv_a + bg_lin[0] * alpha,
                worst_base[1] * inv_a + bg_lin[1] * alpha,
                worst_base[2] * inv_a + bg_lin[2] * alpha,
            ];
            for (role, tok) in [
                ("fg", tokens.fg),
                ("fg_secondary", tokens.fg_secondary),
                ("fg_muted", tokens.fg_muted),
                ("good", tokens.good),
                ("warn", tokens.warn),
                ("bad", tokens.bad),
            ] {
                let ratio = effective_contrast(tok, bar_worst_lin);
                if ratio < 4.5 {
                    return Err(Failure::assert(
                        "bar-glass-low-contrast",
                        format!("{name}@{alpha} {role}: {ratio:.2}:1 < 4.5:1 on worst glass"),
                    ));
                }
            }
        }
    }

    let tokyo_theme = tokyo.to_theme();
    tokyo_theme
        .check_invariants()
        .map_err(|e| Failure::assert("tokyo-to-theme-invariant", e.to_string()))?;
    if (tokyo_theme.bar.glassy_alpha - 0.35).abs() > 1e-6 {
        return Err(Failure::assert(
            "tokyo-bar-alpha-unclamped",
            format!(
                "expected tokyo.to_theme().bar.glassy_alpha == 0.35, got {}",
                tokyo_theme.bar.glassy_alpha
            ),
        ));
    }

    let theme_json_path = root.join("bar-alpha-roundtrip-theme.json");
    fs::write(
        &theme_json_path,
        r#"{"bar":{"height":32,"paddingX":14,"background":"glassy","background-alpha":0.9,"glassyAlpha":0.14}}"#,
    )
    .map_err(|e| Failure::assert("write-theme-json", e.to_string()))?;
    let paths = ExternalTargetPaths {
        gary_theme_json: Some(theme_json_path.clone()),
        ..ExternalTargetPaths::default()
    };
    let (writes, errors) = try_render_target_writes(tokyo, &paths);
    if !errors.is_empty() {
        return Err(Failure::assert(
            "bar-alpha-write-errors",
            format!("{errors:?}"),
        ));
    }
    let write = writes
        .iter()
        .find(|w| w.path == theme_json_path)
        .ok_or_else(|| Failure::assert("bar-alpha-write-missing", "missing theme.json write"))?;
    if write.content.contains("\"background-alpha\"") {
        return Err(Failure::assert(
            "legacy-background-alpha-key",
            format!(
                "theme.json must not retain legacy background-alpha:\n{}",
                write.content
            ),
        ));
    }
    let parsed = Theme::parse_json(&write.content, &tokyo.palette).map_err(|e| {
        Failure::assert(
            "bar-alpha-theme-json-invalid",
            format!("{e}\n{}", write.content),
        )
    })?;
    if (parsed.bar.glassy_alpha - 0.35).abs() > 1e-6 {
        return Err(Failure::assert(
            "bar-alpha-parsed-mismatch",
            format!("expected glassyAlpha 0.35, got {}", parsed.bar.glassy_alpha),
        ));
    }
    Ok(())
}
