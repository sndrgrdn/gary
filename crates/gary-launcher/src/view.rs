//! Tinted Glass Rune view builder for `gary-launcher`.

use gary_ui::{
    ActionHint, GlassKind, ListRowProps, ThemeTokens, action_footer, empty_state,
    glass_surface_with_kind, hairline, inset, list_row, section_label,
};
use rune::{El, TextStyle, col, el, row, text};

use crate::state::{LauncherPhase, LauncherState, ResultItem};

/// Default logical width of the launcher glass surface in points.
pub const LAUNCHER_WIDTH: f32 = 560.0;

const SEARCH_BAR_HEIGHT: f32 = 52.0;
const PLACEHOLDER_TEXT: &str = "Search apps, math, units…";

/// Renders the launcher state into a Tinted Glass Rune [`El`] tree.
///
/// When hidden, returns an empty zero-size placeholder element. When open, renders the
/// `52pt` search bar, hairline divider, optional Calculator section, Applications section
/// (`30pt` monochrome rows), and keyboard hint footer aligned on the `x=16` axis.
#[must_use]
pub fn render_launcher(state: &LauncherState, tokens: &ThemeTokens) -> El {
    match state.phase() {
        LauncherPhase::Hidden => el().key("launcher.hidden"),
        LauncherPhase::Open {
            query,
            selected,
            results,
        } => {
            let mut sections: Vec<El> = Vec::with_capacity(5);
            sections.push(render_search_bar(query, tokens));
            sections.push(hairline(tokens).key("launcher.search.hairline"));
            sections.push(render_results(results, *selected, tokens));
            sections.push(action_footer(
                tokens,
                &[
                    ActionHint::new("↑↓", "Navigate"),
                    ActionHint::new("↩", "Open"),
                    ActionHint::new("Esc", "Close"),
                ],
            ));

            glass_surface_with_kind(
                tokens,
                GlassKind::Glass,
                LAUNCHER_WIDTH,
                16.0,
                0.0,
                0.0,
                0.0,
                sections,
            )
            .key("launcher.surface")
        }
    }
}

fn render_search_bar(query: &str, tokens: &ThemeTokens) -> El {
    let query_el = if query.is_empty() {
        text(PLACEHOLDER_TEXT)
            .key("launcher.query.placeholder")
            .grow(1.0)
            .font(TextStyle::new(16.0, 400.0))
            .color(tokens.fg_muted)
            .nowrap()
            .truncate()
    } else {
        text(query)
            .key("launcher.query.text")
            .grow(1.0)
            .font(TextStyle::new(16.0, 400.0))
            .color(tokens.fg)
            .nowrap()
            .truncate()
    };

    row()
        .key("launcher.search")
        .w_full()
        .h(SEARCH_BAR_HEIGHT)
        .px(16.0)
        .gap(10.0)
        .items_center()
        .child(
            el().key("launcher.search.icon")
                .size(16.0, 16.0)
                .center()
                .child(
                    text("⌕")
                        .font(TextStyle::new(15.0, 500.0))
                        .color(tokens.fg_muted)
                        .nowrap(),
                ),
        )
        .child(query_el)
}

fn render_results(results: &[ResultItem], selected: usize, tokens: &ThemeTokens) -> El {
    if results.is_empty() {
        return empty_state(tokens, "No matching apps").key("launcher.empty");
    }

    let mut body = col().key("launcher.results").w_full();
    let mut calc_item = None;
    let mut app_items: Vec<(usize, &crate::catalog::AppEntry)> = Vec::new();

    for (idx, item) in results.iter().enumerate() {
        match item {
            ResultItem::Calc(calc_res) => calc_item = Some((idx, calc_res)),
            ResultItem::App(app) => app_items.push((idx, app)),
        }
    }

    if let Some((idx, calc_res)) = calc_item {
        body = body
            .child(inset(16.0, 4.0, [section_label(tokens, "Calculator")]).pt(10.0))
            .child(
                inset(
                    8.0,
                    2.0,
                    [list_row(
                        tokens,
                        ListRowProps {
                            label: &calc_res.value,
                            meta: Some(&calc_res.expression),
                            selected: idx == selected,
                            key: Some("launcher.calc.row"),
                            ..ListRowProps::default()
                        },
                    )],
                )
                .py(4.0),
            );
        if !app_items.is_empty() {
            body = body.child(inset(16.0, 0.0, [hairline(tokens)]));
        }
    }

    if !app_items.is_empty() {
        let rows: Vec<El> = app_items
            .iter()
            .map(|&(idx, app)| {
                let row_key = format!("launcher.app.{idx}");
                list_row(
                    tokens,
                    ListRowProps {
                        label: &app.name,
                        meta: Some("Application"),
                        selected: idx == selected,
                        key: Some(&row_key),
                        ..ListRowProps::default()
                    },
                )
            })
            .collect();

        body = body
            .child(inset(16.0, 4.0, [section_label(tokens, "Applications")]).pt(10.0))
            .child(inset(8.0, 2.0, rows).py(6.0));
    }

    body
}
