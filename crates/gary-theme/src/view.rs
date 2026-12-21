//! Tinted Glass Rune view for the `gary-theme` interactive picker.

use gary_types::Rgba;
use gary_ui::tokens::rgba_to_color;
use gary_ui::{
    ActionHint, GlassKind, ListRowProps, ThemeTokens, action_footer, empty_state,
    glass_surface_with_kind, hairline, inset, list_row, panel_header,
};
use rune::{El, ScrollSpec, TextStyle, TxHandler, col, el, row, text};

use crate::catalog::NamedPalette;
use crate::state::{ThemePickerState, filter_catalog};

/// Default logical width of the theme picker glass panel.
pub const PICKER_WIDTH: f32 = 360.0;

/// Maximum logical height of the scrollable theme list viewport.
pub const PICKER_LIST_MAX_HEIGHT: f32 = 360.0;

const FILTER_BAR_HEIGHT: f32 = 38.0;
const FILTER_PLACEHOLDER: &str = "Filter themes…";

/// Returns the stable Rune element key for the row representing `palette_id`.
#[must_use]
pub fn row_key(palette_id: &str) -> String {
    format!("theme.row.{palette_id}")
}

fn render_filter_bar(
    query: &str,
    match_count: usize,
    total_count: usize,
    tokens: &ThemeTokens,
) -> El {
    let input_el = if query.is_empty() {
        text(FILTER_PLACEHOLDER)
            .key("theme.filter.placeholder")
            .grow(1.0)
            .min_w(0.0)
            .font(TextStyle::new(13.0, 400.0))
            .color(tokens.fg_muted)
            .nowrap()
            .truncate()
    } else {
        row()
            .key("theme.filter.text")
            .grow(1.0)
            .min_w(0.0)
            .items_center()
            .child(
                text(query)
                    .min_w(0.0)
                    .shrink()
                    .font(TextStyle::new(13.0, 400.0))
                    .color(tokens.fg)
                    .nowrap()
                    .truncate(),
            )
            .child(
                el().key("theme.filter.caret")
                    .w(1.5)
                    .h(16.0)
                    .radius(1.0)
                    .fill(tokens.accent),
            )
    };

    let mut bar = row()
        .key("theme.filter")
        .w_full()
        .h(FILTER_BAR_HEIGHT)
        .px(16.0)
        .gap(8.0)
        .items_center()
        .child(
            el().size(14.0, 14.0).center().child(
                text("⌕")
                    .font(TextStyle::new(13.5, 500.0))
                    .color(tokens.fg_muted)
                    .nowrap(),
            ),
        )
        .child(input_el);

    if !query.is_empty() {
        bar = bar.child(
            text(format!("{match_count}/{total_count}"))
                .key("theme.filter.count")
                .font(TextStyle::new(11.0, 400.0).features("'tnum' 1"))
                .color(tokens.fg_muted)
                .nowrap(),
        );
    }
    bar
}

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

fn render_picker_inner(
    state: &ThemePickerState,
    catalog: &[NamedPalette],
    tokens: &ThemeTokens,
    on_row_press: Option<&dyn Fn(usize) -> TxHandler>,
) -> El {
    let (active_id, query, selected, is_previewing) = match state {
        ThemePickerState::Hidden { .. } => {
            return el().key("theme.hidden").size(0.0, 0.0);
        }
        ThemePickerState::Open {
            active_id,
            query,
            selected,
        } => (active_id, query.as_str(), *selected, false),
        ThemePickerState::Previewing {
            active_id,
            query,
            selected,
        } => (active_id, query.as_str(), *selected, true),
    };

    let filtered = filter_catalog(catalog, query);
    let status_badge = if is_previewing {
        "Previewing"
    } else {
        "Active"
    };
    let header = col()
        .w_full()
        .child(inset(
            16.0,
            0.0,
            [
                panel_header(
                    tokens,
                    "Theme",
                    Some(
                        text(status_badge)
                            .font(TextStyle::new(11.0, 500.0))
                            .color(if is_previewing {
                                tokens.fg
                            } else {
                                tokens.fg_muted
                            })
                            .nowrap(),
                    ),
                )
                .py(10.0),
                hairline(tokens).key("theme.hairline"),
            ],
        ))
        .child(render_filter_bar(
            query,
            filtered.len(),
            catalog.len(),
            tokens,
        ))
        .child(inset(
            16.0,
            0.0,
            [hairline(tokens).key("theme.filter.hairline")],
        ));

    let body = if catalog.is_empty() {
        inset(16.0, 0.0, [empty_state(tokens, "No themes available")]).py(8.0)
    } else if filtered.is_empty() {
        inset(16.0, 0.0, [empty_state(tokens, "No matching themes")]).py(8.0)
    } else {
        let rows: Vec<El> = filtered
            .iter()
            .enumerate()
            .map(|(idx, &(_, palette))| {
                let is_selected = idx == selected;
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
                            .color(tokens.fg)
                            .nowrap(),
                    );
                }

                let key = row_key(&palette.id);
                let row_el = list_row(
                    tokens,
                    ListRowProps {
                        label: &palette.name,
                        icon: None,
                        meta: None,
                        trailing: Some(trailing),
                        selected: is_selected,
                        disabled: false,
                        key: Some(&key),
                    },
                );
                match on_row_press {
                    Some(make_handler) => row_el.on_press(make_handler(idx)),
                    None => row_el,
                }
            })
            .collect();
        col()
            .key("theme.list.scroll")
            .w_full()
            .max_h(PICKER_LIST_MAX_HEIGHT)
            .scroll(ScrollSpec::default())
            .child(inset(8.0, 2.0, rows).py(8.0))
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

/// Renders the Tinted Glass theme picker Rune element tree without pointer handlers.
///
/// When `state` is [`ThemePickerState::Hidden`], returns an empty zero-sized element.
#[must_use]
pub fn render_theme_picker(
    state: &ThemePickerState,
    catalog: &[NamedPalette],
    tokens: &ThemeTokens,
) -> El {
    render_picker_inner(state, catalog, tokens, None)
}

/// Renders the Tinted Glass theme picker Rune element tree with `on_row_press` attached to every
/// theme row for pointer selection and confirmation.
#[must_use]
pub fn render_theme_picker_interactive<F>(
    state: &ThemePickerState,
    catalog: &[NamedPalette],
    tokens: &ThemeTokens,
    on_row_press: F,
) -> El
where
    F: Fn(usize) + Clone + 'static,
{
    let make_handler = move |idx: usize| {
        let cb = on_row_press.clone();
        TxHandler::any(move |_tx| cb(idx))
    };
    render_picker_inner(state, catalog, tokens, Some(&make_handler))
}
