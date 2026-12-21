//! Tinted Glass Rune view builder for `gary-launcher`.

use std::sync::Arc;

use gary_ui::{
    ActionHint, GlassKind, ListRowProps, ThemeTokens, action_footer, empty_state,
    glass_surface_with_kind, hairline, inset, list_row, section_label,
};
use rune::{El, ScrollSpec, SurfaceFit, TextStyle, TxHandler, col, el, row, text};

use crate::icons::AppIconCache;
use crate::state::{
    CALC_ROW_KEY, LauncherPhase, LauncherState, QuerySelection, ResultItem, app_row_key,
    clamp_char_boundary,
};

/// Default logical width of the launcher glass surface in points.
pub const LAUNCHER_WIDTH: f32 = 560.0;

/// Maximum logical height of the scrollable results viewport in points.
pub const RESULTS_MAX_HEIGHT: f32 = 360.0;

const SEARCH_BAR_HEIGHT: f32 = 52.0;
const PLACEHOLDER_TEXT: &str = "Search apps, math, units…";

/// Callback invoked when a user clicks a result row at the given index.
pub type ActivateRowFn = Arc<dyn Fn(usize) + Send + Sync>;

/// Renders the launcher state into a Tinted Glass Rune [`El`] tree without click handlers.
#[must_use]
pub fn render_launcher(state: &LauncherState, tokens: &ThemeTokens) -> El {
    render_launcher_with_icons(state, tokens, None, None)
}

/// Renders the launcher state into a Tinted Glass Rune [`El`] tree with optional click-to-launch
/// handlers attached to each result row.
#[must_use]
pub fn render_launcher_interactive(
    state: &LauncherState,
    tokens: &ThemeTokens,
    on_activate: Option<&ActivateRowFn>,
) -> El {
    render_launcher_with_icons(state, tokens, None, on_activate)
}

/// Renders the launcher state into a Tinted Glass Rune [`El`] tree with optional cached `.app`
/// icons and click-to-launch handlers.
#[must_use]
pub fn render_launcher_with_icons(
    state: &LauncherState,
    tokens: &ThemeTokens,
    icons: Option<&AppIconCache>,
    on_activate: Option<&ActivateRowFn>,
) -> El {
    match state.phase() {
        LauncherPhase::Hidden => el().key("launcher.hidden"),
        LauncherPhase::Open {
            query,
            selection,
            selected,
            results,
        } => {
            let sections = vec![
                render_search_bar(query, *selection, tokens),
                hairline(tokens).key("launcher.search.hairline"),
                render_results(results, *selected, tokens, icons, on_activate),
                action_footer(
                    tokens,
                    &[
                        ActionHint::new("↑↓", "Navigate"),
                        ActionHint::new("↩", "Open"),
                        ActionHint::new("⌘C", "Copy"),
                        ActionHint::new("Esc", "Close"),
                    ],
                ),
            ];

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

fn render_search_bar(query: &str, selection: QuerySelection, tokens: &ThemeTokens) -> El {
    let query_el = if query.is_empty() {
        text(PLACEHOLDER_TEXT)
            .key("launcher.query.placeholder")
            .grow(1.0)
            .min_w(0.0)
            .font(TextStyle::new(16.0, 400.0))
            .color(tokens.fg_muted)
            .nowrap()
            .truncate()
    } else {
        match selection {
            QuerySelection::All => row()
                .grow(1.0)
                .min_w(0.0)
                .clip_rounded(0.0)
                .items_center()
                .child(
                    el().key("launcher.query.selected")
                        .max_w_full()
                        .min_w(0.0)
                        .shrink()
                        .px(3.0)
                        .py(1.0)
                        .radius(4.0)
                        .fill(tokens.selected)
                        .clip_rounded(4.0)
                        .child(
                            text(query)
                                .key("launcher.query.text")
                                .min_w(0.0)
                                .max_w_full()
                                .font(TextStyle::new(16.0, 400.0))
                                .color(tokens.fg)
                                .nowrap()
                                .truncate(),
                        ),
                ),
            QuerySelection::Caret(pos) => {
                let split_at = clamp_char_boundary(query, pos);
                let (before, after) = query.split_at(split_at);
                let mut content = row()
                    .key("launcher.query.text")
                    .grow(1.0)
                    .min_w(0.0)
                    .clip_rounded(0.0)
                    .items_center();
                if !before.is_empty() {
                    content = content.child(
                        text(before)
                            .min_w(0.0)
                            .shrink()
                            .font(TextStyle::new(16.0, 400.0))
                            .color(tokens.fg)
                            .nowrap()
                            .truncate(),
                    );
                }
                content = content.child(
                    el().key("launcher.query.caret")
                        .w(1.5)
                        .h(18.0)
                        .radius(1.0)
                        .fill(tokens.accent),
                );
                if !after.is_empty() {
                    content = content.child(
                        text(after)
                            .min_w(0.0)
                            .shrink()
                            .font(TextStyle::new(16.0, 400.0))
                            .color(tokens.fg)
                            .nowrap()
                            .truncate(),
                    );
                }
                content
            }
        }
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

fn render_results(
    results: &[ResultItem],
    selected: usize,
    tokens: &ThemeTokens,
    icons: Option<&AppIconCache>,
    on_activate: Option<&ActivateRowFn>,
) -> El {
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
        let is_selected = idx == selected;
        let calc_row = attach_activate(
            list_row(
                tokens,
                ListRowProps {
                    label: &calc_res.value,
                    icon: Some(render_badge("=", is_selected, tokens)),
                    meta: Some(&calc_res.expression),
                    selected: is_selected,
                    key: Some(CALC_ROW_KEY),
                    ..ListRowProps::default()
                },
            ),
            idx,
            on_activate,
        );

        body = body
            .child(inset(16.0, 4.0, [section_label(tokens, "Calculator")]).pt(10.0))
            .child(inset(8.0, 2.0, [calc_row]).py(4.0));
        if !app_items.is_empty() {
            body = body.child(inset(16.0, 0.0, [hairline(tokens)]));
        }
    }

    if !app_items.is_empty() {
        let rows: Vec<El> = app_items
            .iter()
            .map(|&(idx, app)| {
                let row_key = app_row_key(idx);
                let is_selected = idx == selected;
                let icon = if let Some(img) = icons.and_then(|cache| cache.get(&app.path)) {
                    el().size(18.0, 18.0)
                        .radius(4.0)
                        .clip_rounded(4.0)
                        .pixels_fit(img.pixels(), SurfaceFit::Fit)
                } else {
                    let monogram = app_monogram(&app.name);
                    render_badge(&monogram, is_selected, tokens)
                };
                attach_activate(
                    list_row(
                        tokens,
                        ListRowProps {
                            label: &app.name,
                            icon: Some(icon),
                            meta: Some("Application"),
                            selected: is_selected,
                            key: Some(&row_key),
                            ..ListRowProps::default()
                        },
                    ),
                    idx,
                    on_activate,
                )
            })
            .collect();

        body = body
            .child(inset(16.0, 4.0, [section_label(tokens, "Applications")]).pt(10.0))
            .child(inset(8.0, 2.0, rows).py(6.0));
    }

    col()
        .key("launcher.results.scroll")
        .w_full()
        .max_h(RESULTS_MAX_HEIGHT)
        .scroll(ScrollSpec::default())
        .child(body)
}

fn attach_activate(row_el: El, idx: usize, on_activate: Option<&ActivateRowFn>) -> El {
    match on_activate {
        Some(cb) => {
            let cb = Arc::clone(cb);
            row_el.on_press(TxHandler::any(move |_tx| {
                cb(idx);
            }))
        }
        None => row_el,
    }
}

fn app_monogram(name: &str) -> String {
    name.chars()
        .find(|ch| ch.is_alphanumeric())
        .map_or_else(|| "•".to_owned(), |ch| ch.to_uppercase().to_string())
}

fn render_badge(glyph: &str, selected: bool, tokens: &ThemeTokens) -> El {
    let fg = if selected {
        tokens.fg
    } else {
        tokens.fg_secondary
    };
    el().size(18.0, 18.0)
        .radius(5.0)
        .fill(if selected { tokens.press } else { tokens.hover })
        .border(1.0, tokens.border_subtle)
        .center()
        .child(
            text(glyph)
                .font(TextStyle::new(10.0, 600.0))
                .color(fg)
                .nowrap(),
        )
}
