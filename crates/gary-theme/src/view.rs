//! Tinted Glass Rune view for the `gary-theme` interactive picker.

use gary_types::Rgba;
use gary_ui::tokens::rgba_to_color;
use gary_ui::{
    ActionHint, GlassKind, ListRowProps, ThemeTokens, action_footer, empty_state,
    glass_surface_with_kind, hairline, inset, list_row, panel_header,
};
use rune::{El, TextStyle, el, row, text};

use crate::catalog::NamedPalette;
use crate::state::ThemePickerState;

/// Default logical width of the theme picker glass panel.
pub const PICKER_WIDTH: f32 = 360.0;

fn swatch_dot(color: Rgba, border: rune::Color) -> El {
    el().size(9.0, 9.0)
        .radius(4.5)
        .fill(rgba_to_color(color, 1.0))
        .border(0.75, border)
}

fn palette_swatches(palette: &NamedPalette, tokens: &ThemeTokens) -> El {
    let bg = palette.color_or("background", Rgba::from_u8(0x16, 0x16, 0x1e, 0xff));
    let fg = palette.color_or("foreground", Rgba::from_u8(0xe5, 0xe9, 0xf0, 0xff));
    let accent = palette.color_or("accent", fg);
    let good = palette.color_or("good", Rgba::from_u8(0x9e, 0xce, 0x6a, 0xff));

    row()
        .gap(3.0)
        .items_center()
        .child(swatch_dot(bg, tokens.border))
        .child(swatch_dot(fg, tokens.border))
        .child(swatch_dot(accent, tokens.border))
        .child(swatch_dot(good, tokens.border))
}

/// Renders the Tinted Glass theme picker Rune element tree.
///
/// When `state` is [`ThemePickerState::Hidden`], returns an empty zero-sized element.
#[must_use]
pub fn render_theme_picker(
    state: &ThemePickerState,
    catalog: &[NamedPalette],
    tokens: &ThemeTokens,
) -> El {
    let ThemePickerState::Open {
        active_id,
        selected,
        previewing,
    } = state
    else {
        return el().key("theme.hidden").size(0.0, 0.0);
    };

    let status_badge = if *previewing { "Previewing" } else { "Active" };
    let header = inset(
        16.0,
        8.0,
        [
            panel_header(
                tokens,
                "Theme",
                Some(
                    text(status_badge)
                        .font(TextStyle::new(11.0, 500.0))
                        .color(if *previewing {
                            tokens.accent
                        } else {
                            tokens.fg_muted
                        })
                        .nowrap(),
                ),
            )
            .py(12.0),
            hairline(tokens).key("theme.hairline"),
        ],
    );

    let body = if catalog.is_empty() {
        inset(16.0, 0.0, [empty_state(tokens, "No themes available")]).py(8.0)
    } else {
        let rows: Vec<El> = catalog
            .iter()
            .enumerate()
            .map(|(idx, palette)| {
                let is_selected = idx == *selected;
                let is_active = palette.id == *active_id;
                let mode_label = if palette.is_dark { "Dark" } else { "Light" };

                let mut trailing = row()
                    .gap(8.0)
                    .items_center()
                    .child(palette_swatches(palette, tokens));
                trailing = trailing.child(
                    text(mode_label)
                        .font(TextStyle::new(11.0, 400.0))
                        .color(tokens.fg_muted)
                        .nowrap(),
                );
                if is_active {
                    trailing = trailing.child(
                        text("✓")
                            .font(TextStyle::new(11.5, 600.0))
                            .color(tokens.accent)
                            .nowrap(),
                    );
                }

                let row_key = format!("theme.row.{}", palette.id);
                list_row(
                    tokens,
                    ListRowProps {
                        label: &palette.name,
                        icon: None,
                        meta: None,
                        trailing: Some(trailing),
                        selected: is_selected,
                        disabled: false,
                        key: Some(&row_key),
                    },
                )
            })
            .collect();
        inset(8.0, 2.0, rows).py(8.0)
    };

    let footer = action_footer(
        tokens,
        &[
            ActionHint::new("↑↓", "Preview"),
            ActionHint::new("↩", "Apply"),
            ActionHint::new("Esc", "Revert"),
        ],
    );

    glass_surface_with_kind(
        tokens,
        GlassKind::Glass,
        PICKER_WIDTH,
        16.0,
        0.0,
        0.0,
        0.0,
        [header, body, footer],
    )
}
