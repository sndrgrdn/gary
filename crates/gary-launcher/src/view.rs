//! Tinted Glass Rune view builder for `gary-launcher`.

use std::collections::BTreeMap;
use std::sync::Arc;

use gary_ui::{
    ActionHint, GlassKind, ListRowProps, ThemeTokens, action_footer, empty_state,
    glass_surface_with_kind, hairline, list_row_with_interactive, section_label,
};
use rune::{El, Pixels, ScrollSpec, SurfaceFit, TextStyle, TxHandler, col, el, row, text};

use crate::search::{AppEntry, BuiltInCommand, LauncherRow};
use crate::state::{
    CALC_ROW_KEY, LauncherPhase, QuerySelection, clamp_char_boundary, result_row_key,
};

/// Default logical width of the launcher glass surface in points.
pub const LAUNCHER_WIDTH: f32 = 560.0;

/// Logical height of the single-line search bar in points.
pub const SEARCH_BAR_HEIGHT: f32 = 52.0;

/// Maximum logical height of the scrollable results viewport in points.
pub const RESULTS_MAX_HEIGHT: f32 = 360.0;

const PLACEHOLDER_TEXT: &str = "Search apps, math, conversions, commands...";

/// Callback invoked when a user clicks a result row at the given index.
pub type ActivateRowFn = Arc<dyn Fn(usize) + Send + Sync>;

/// Renders the launcher phase into a Tinted Glass Rune [`El`] tree without click handlers.
#[must_use]
pub fn render_launcher(
    phase: &LauncherPhase,
    tokens: &ThemeTokens,
    icons: &BTreeMap<String, Pixels>,
) -> El {
    render_launcher_interactive(phase, tokens, icons, None)
}

/// Renders the launcher phase into a Tinted Glass Rune [`El`] tree with optional click-to-submit
/// handlers attached to each result row.
#[must_use]
pub fn render_launcher_interactive(
    phase: &LauncherPhase,
    tokens: &ThemeTokens,
    icons: &BTreeMap<String, Pixels>,
    on_activate: Option<&ActivateRowFn>,
) -> El {
    match phase {
        LauncherPhase::Hidden => el().key("launcher.hidden"),
        LauncherPhase::Open {
            query,
            selection,
            results,
            selected,
            confirming,
        } => {
            let mut sections = vec![render_search_bar(query, *selection, tokens)];
            if !query.trim().is_empty() {
                sections.push(hairline(tokens).key("launcher.search.hairline"));
                sections.push(render_results(
                    query,
                    results,
                    *selected,
                    *confirming,
                    tokens,
                    icons,
                    on_activate,
                ));
                let hints: &[ActionHint<'_>] = if results.is_empty() {
                    &[ActionHint::new("Esc", "Close")]
                } else {
                    &[
                        ActionHint::new("↑↓", "Navigate"),
                        ActionHint::new("↩", "Open"),
                        ActionHint::new("⌘↩", "Reveal"),
                        ActionHint::new("⌘C", "Copy"),
                        ActionHint::new("Esc", "Close"),
                    ]
                };
                sections.push(action_footer(tokens, hints));
            }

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
                        .shrink_by(0.0)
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
    query: &str,
    results: &[LauncherRow],
    selected: usize,
    confirming: Option<BuiltInCommand>,
    tokens: &ThemeTokens,
    icons: &BTreeMap<String, Pixels>,
    on_activate: Option<&ActivateRowFn>,
) -> El {
    if results.is_empty() {
        return empty_state(tokens, "No matching results").key("launcher.empty");
    }

    let mut body = col().key("launcher.results").w_full();
    let mut calc_item = None;
    let mut app_items: Vec<(usize, &AppEntry)> = Vec::new();
    let mut cmd_items: Vec<(usize, BuiltInCommand)> = Vec::new();

    for (idx, item) in results.iter().enumerate() {
        match item {
            LauncherRow::Math(math_res) => calc_item = Some((idx, math_res)),
            LauncherRow::App(app) => app_items.push((idx, app)),
            LauncherRow::Command(cmd) => cmd_items.push((idx, *cmd)),
        }
    }

    let expr = query.trim();
    let mut wrote_section = false;

    if let Some((idx, math_res)) = calc_item {
        let is_selected = idx == selected;
        let calc_row = attach_activate(
            list_row_with_interactive(
                tokens,
                ListRowProps {
                    label: &math_res.display,
                    icon: Some(render_badge("=", is_selected, false, tokens)),
                    meta: Some(expr),
                    selected: is_selected,
                    key: Some(CALC_ROW_KEY),
                    ..ListRowProps::default()
                },
                true,
            ),
            idx,
            on_activate,
        );
        body = body
            .child(inset(16.0, 4.0, [section_label(tokens, "Calculator")]).pt(10.0))
            .child(inset(8.0, 2.0, [calc_row]).py(4.0));
        wrote_section = true;
    }

    if !app_items.is_empty() {
        if wrote_section {
            body = body.child(inset(16.0, 0.0, [hairline(tokens)]));
        }
        let rows: Vec<El> = app_items
            .iter()
            .map(|&(idx, app)| {
                let row_key = result_row_key(idx);
                let is_selected = idx == selected;
                let icon = if let Some(pixels) = icons.get(&app.path) {
                    el().size(18.0, 18.0)
                        .radius(4.0)
                        .clip_rounded(4.0)
                        .pixels_fit(pixels, SurfaceFit::Fit)
                } else {
                    let monogram = app_monogram(&app.name);
                    render_badge(&monogram, is_selected, false, tokens)
                };
                attach_activate(
                    list_row_with_interactive(
                        tokens,
                        ListRowProps {
                            label: &app.name,
                            icon: Some(icon),
                            meta: Some("Application"),
                            selected: is_selected,
                            key: Some(&row_key),
                            ..ListRowProps::default()
                        },
                        true,
                    ),
                    idx,
                    on_activate,
                )
            })
            .collect();

        body = body
            .child(inset(16.0, 4.0, [section_label(tokens, "Applications")]).pt(10.0))
            .child(inset(8.0, 2.0, rows).py(6.0));
        wrote_section = true;
    }

    if !cmd_items.is_empty() {
        if wrote_section {
            body = body.child(inset(16.0, 0.0, [hairline(tokens)]));
        }
        let rows: Vec<El> = cmd_items
            .iter()
            .map(|&(idx, cmd)| {
                let row_key = result_row_key(idx);
                let is_selected = idx == selected;
                let is_confirming = confirming == Some(cmd);
                let is_warn = cmd.needs_confirm();
                let glyph = if is_warn { "!" } else { "⌘" };
                let label = if is_confirming {
                    cmd.confirm_prompt()
                } else {
                    cmd.title()
                };
                let trailing = is_confirming.then(|| {
                    text("Confirm")
                        .font(TextStyle::new(11.0, 600.0))
                        .color(tokens.warn)
                        .nowrap()
                        .shrink_by(0.0)
                });
                let meta = (!is_confirming).then_some(cmd.subtitle());
                attach_activate(
                    list_row_with_interactive(
                        tokens,
                        ListRowProps {
                            label,
                            icon: Some(render_badge(glyph, is_selected, is_warn, tokens)),
                            meta,
                            trailing,
                            selected: is_selected,
                            key: Some(&row_key),
                            ..ListRowProps::default()
                        },
                        true,
                    ),
                    idx,
                    on_activate,
                )
            })
            .collect();

        body = body
            .child(inset(16.0, 4.0, [section_label(tokens, "Commands")]).pt(10.0))
            .child(inset(8.0, 2.0, rows).py(6.0));
    }

    col()
        .key("launcher.results.scroll")
        .w_full()
        .max_h(RESULTS_MAX_HEIGHT)
        .scroll(ScrollSpec::default())
        .child(body)
}

fn inset(px: f32, gap: f32, children: impl IntoIterator<Item = El>) -> El {
    col().w_full().px(px).gap(gap).children(children)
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

fn render_badge(glyph: &str, selected: bool, warn: bool, tokens: &ThemeTokens) -> El {
    let fg = if warn {
        tokens.warn
    } else if selected {
        tokens.fg
    } else {
        tokens.fg_secondary
    };
    let border = if warn {
        tokens.warn.alpha(0.45)
    } else {
        tokens.border_subtle
    };
    el().size(18.0, 18.0)
        .radius(5.0)
        .fill(if selected { tokens.press } else { tokens.hover })
        .border(1.0, border)
        .center()
        .child(
            text(glyph)
                .font(TextStyle::new(10.0, 600.0))
                .color(fg)
                .nowrap(),
        )
}
