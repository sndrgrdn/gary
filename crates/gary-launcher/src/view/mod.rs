//! Tinted Glass Rune view builder for `gary-launcher`.

mod subviews;

pub use subviews::{render_calc_history_view, render_emoji_view, render_schedule_view};

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use gary_types::{CalendarEvent, CalendarSnapshot};
use gary_ui::{
    ActionHint, GlassKind, ListRowProps, ThemeTokens, action_footer, empty_state,
    glass_surface_with_kind, hairline, list_row_with_interactive, section_label,
};
use rune::{
    Color, El, Pixels, ScrollSpec, SurfaceFit, SvgRasterOptions, TextStyle, TxHandler, col, el,
    row, svg_rgba_with_options, text,
};

use crate::calc_history::CalcHistoryStore;
use crate::emoji::EmojiPrefsStore;
use crate::prefs::LauncherPrefsStore;
use crate::search::{AppEntry, BuiltInCommand, LauncherRow};
use crate::state::{
    CALC_ROW_KEY, LauncherPhase, LauncherSubView, QuerySelection, clamp_char_boundary,
    result_row_key,
};

/// Default logical width of the launcher glass surface in points.
pub const LAUNCHER_WIDTH: f32 = 560.0;

/// Logical height of the single-line search bar in points.
pub const SEARCH_BAR_HEIGHT: f32 = 52.0;

/// Maximum logical height of the scrollable results viewport in points.
pub const RESULTS_MAX_HEIGHT: f32 = 360.0;

/// Transparent outer bleed margin reserved around the glass card for Rune's outer drop shadow.
pub const LAUNCHER_SHADOW_PAD: f32 = 14.0;

const PLACEHOLDER_TEXT: &str = "Search apps, math, conversions, commands...";
const SEARCH_ICON_SIZE: f32 = 20.0;
const SEARCH_ICON_RASTER_PX: u32 = 40;
const SEARCH_ICON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/></svg>"##;
const CALC_META_MAX_WIDTH: f32 = 240.0;
const QUERY_WINDOW_BUDGET_PT: u32 = 440;
const QUERY_ELLIPSIS_PT: u32 = 14;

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

/// Renders the launcher wrapped in [`LAUNCHER_SHADOW_PAD`] transparent bleed margin when open.
#[must_use]
pub fn render_launcher_padded(
    phase: &LauncherPhase,
    tokens: &ThemeTokens,
    icons: &BTreeMap<String, Pixels>,
    on_activate: Option<&ActivateRowFn>,
) -> El {
    let card = render_launcher_interactive(phase, tokens, icons, on_activate);
    match phase {
        LauncherPhase::Hidden => card,
        LauncherPhase::Open { .. } => el()
            .px(LAUNCHER_SHADOW_PAD)
            .py(LAUNCHER_SHADOW_PAD)
            .child(card),
    }
}

/// Renders any Launcher sub-view (`Root`, `Emoji`, `Schedule`, `CalcHistory`) wrapped in
/// [`LAUNCHER_SHADOW_PAD`] transparent bleed margin when open.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn render_launcher_full_padded(
    phase: &LauncherPhase,
    sub_view: LauncherSubView,
    prefs: &LauncherPrefsStore,
    emoji_prefs: &EmojiPrefsStore,
    calc_history: &CalcHistoryStore,
    calendar: &CalendarSnapshot,
    now_secs: u64,
    utc_offset_secs: i32,
    tokens: &ThemeTokens,
    icons: &BTreeMap<String, Pixels>,
    on_activate: Option<&ActivateRowFn>,
) -> El {
    let LauncherPhase::Open {
        query,
        selection,
        selected,
        ..
    } = phase
    else {
        return el().key("launcher.hidden");
    };
    let card = match sub_view {
        LauncherSubView::Root => render_launcher_root(
            phase,
            Some(prefs),
            now_secs,
            utc_offset_secs,
            tokens,
            icons,
            on_activate,
        ),
        LauncherSubView::Emoji => render_emoji_view(
            query,
            *selection,
            *selected,
            emoji_prefs,
            tokens,
            on_activate,
        ),
        LauncherSubView::Schedule => render_schedule_view(
            query,
            *selection,
            *selected,
            calendar,
            now_secs,
            utc_offset_secs,
            tokens,
            on_activate,
        ),
        LauncherSubView::CalcHistory => render_calc_history_view(
            query,
            *selection,
            *selected,
            calc_history,
            tokens,
            on_activate,
        ),
    };
    el().px(LAUNCHER_SHADOW_PAD)
        .py(LAUNCHER_SHADOW_PAD)
        .child(card)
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
    render_launcher_root(phase, None, 0, 0, tokens, icons, on_activate)
}

fn render_launcher_root(
    phase: &LauncherPhase,
    prefs: Option<&LauncherPrefsStore>,
    now_secs: u64,
    utc_offset_secs: i32,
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
            let mut sections = vec![render_search_bar(
                query,
                *selection,
                PLACEHOLDER_TEXT,
                tokens,
            )];
            let show_body = !query.trim().is_empty() || !results.is_empty();
            if show_body {
                sections.push(hairline(tokens).key("launcher.search.hairline"));
                sections.push(render_results(
                    query,
                    results,
                    *selected,
                    *confirming,
                    prefs,
                    now_secs,
                    utc_offset_secs,
                    tokens,
                    icons,
                    on_activate,
                ));
                let sel_row = results.get(*selected);
                let is_app = matches!(sel_row, Some(LauncherRow::App(_)));
                let is_math = matches!(sel_row, Some(LauncherRow::Math(_)));
                let is_meeting = matches!(sel_row, Some(LauncherRow::Meeting(_)));
                let is_confirming = matches!(
                    sel_row,
                    Some(LauncherRow::Command(cmd)) if *confirming == Some(*cmd)
                );
                let mut hints: Vec<ActionHint<'_>> = Vec::with_capacity(5);
                if results.is_empty() {
                    hints.push(ActionHint::new("Esc", "Close"));
                } else {
                    hints.push(ActionHint::new("↑↓", "Navigate"));
                    hints.push(if is_confirming {
                        ActionHint::new("↩", "Confirm")
                    } else if is_meeting {
                        ActionHint::new("↩", "Join")
                    } else if is_math {
                        ActionHint::new("↩", "Copy")
                    } else {
                        ActionHint::new("↩", "Open")
                    });
                    if is_app {
                        hints.push(ActionHint::new("⌘↩", "Reveal"));
                    } else if is_math {
                        hints.push(ActionHint::new("⌘↩", "Paste"));
                    } else {
                        hints.push(ActionHint::new("⌘⇧F", "Pin"));
                    }
                    if is_math {
                        hints.push(ActionHint::new("⌘⇧C", "Full"));
                    } else {
                        hints.push(ActionHint::new("⌘C", "Copy"));
                    }
                    hints.push(ActionHint::new("Esc", "Close"));
                }
                sections.push(action_footer(tokens, &hints));
            }

            launcher_surface(tokens, sections)
        }
    }
}

fn render_caret(tokens: &ThemeTokens) -> El {
    el().key("launcher.query.caret")
        .w(1.5)
        .h(18.0)
        .radius(1.0)
        .shrink_by(0.0)
        .fill(tokens.accent)
}

fn estimated_advance_pt(ch: char) -> u32 {
    let cp = ch as u32;
    if (0x1100..=0x115F).contains(&cp)
        || (0x2E80..=0xA4CF).contains(&cp)
        || (0xAC00..=0xD7A3).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || (0xFE10..=0xFE6F).contains(&cp)
        || (0xFF00..=0xFF60).contains(&cp)
        || (0xFFE0..=0xFFE6).contains(&cp)
        || (0x1F300..=0x1FAFF).contains(&cp)
    {
        return 17;
    }
    match ch {
        'W' | 'M' | 'w' | 'm' => 16,
        'G' | 'O' | 'Q' | 'D' | 'H' | 'N' | 'U' | 'A' | 'B' | 'C' | 'E' | 'K' | 'R' => 12,
        'i' | 'l' | 'I' | 'j' | 't' | 'f' | 'r' | '!' | '.' | ',' | ':' | ';' | '|' | '\''
        | ' ' => 6,
        _ => 9,
    }
}

fn text_advance_pt(s: &str) -> u32 {
    s.chars().map(estimated_advance_pt).sum()
}

fn window_tail(s: &str, max_pt: u32) -> Cow<'_, str> {
    if text_advance_pt(s) <= max_pt {
        return Cow::Borrowed(s);
    }
    let budget = max_pt.saturating_sub(QUERY_ELLIPSIS_PT);
    let mut used = 0u32;
    let mut start = s.len();
    for (idx, ch) in s.char_indices().rev() {
        let w = estimated_advance_pt(ch);
        if used.saturating_add(w) > budget && start < s.len() {
            break;
        }
        used = used.saturating_add(w);
        start = idx;
    }
    let mut out = String::with_capacity("…".len() + (s.len() - start));
    out.push('…');
    out.push_str(s.get(start..).unwrap_or(""));
    Cow::Owned(out)
}

fn window_head(s: &str, max_pt: u32) -> Cow<'_, str> {
    if text_advance_pt(s) <= max_pt {
        return Cow::Borrowed(s);
    }
    let budget = max_pt.saturating_sub(QUERY_ELLIPSIS_PT);
    let mut used = 0u32;
    let mut end = 0usize;
    for (idx, ch) in s.char_indices() {
        let w = estimated_advance_pt(ch);
        if used.saturating_add(w) > budget && end > 0 {
            break;
        }
        used = used.saturating_add(w);
        end = idx + ch.len_utf8();
    }
    let mut out = String::with_capacity(end + "…".len());
    out.push_str(s.get(..end).unwrap_or(""));
    out.push('…');
    Cow::Owned(out)
}

fn caret_query_window(query: &str, split_at: usize) -> (Cow<'_, str>, Cow<'_, str>) {
    let (before, after) = query.split_at(split_at);
    let before_w = text_advance_pt(before);
    let after_w = text_advance_pt(after);
    if before_w.saturating_add(after_w) <= QUERY_WINDOW_BUDGET_PT {
        return (Cow::Borrowed(before), Cow::Borrowed(after));
    }
    let after_budget = if before.is_empty() {
        QUERY_WINDOW_BUDGET_PT
    } else {
        after_w.min(QUERY_WINDOW_BUDGET_PT / 3)
    };
    let before_budget = QUERY_WINDOW_BUDGET_PT.saturating_sub(after_budget);
    (
        window_tail(before, before_budget),
        window_head(after, after_budget),
    )
}

fn search_icon(tokens: &ThemeTokens) -> El {
    static SEARCH_ICON: OnceLock<Option<Pixels>> = OnceLock::new();
    let cached = SEARCH_ICON.get_or_init(|| {
        let opts = SvgRasterOptions::new(SEARCH_ICON_RASTER_PX);
        svg_rgba_with_options(SEARCH_ICON_SVG.as_bytes(), &opts)
            .ok()
            .map(|(w, h, rgba)| Pixels::from_rgba(w, h, rgba))
    });
    let mut slot = el()
        .key("launcher.search.icon")
        .size(SEARCH_ICON_SIZE, SEARCH_ICON_SIZE)
        .shrink_by(0.0)
        .center();
    if let Some(pixels) = cached {
        slot = slot.child(
            el().size(SEARCH_ICON_SIZE, SEARCH_ICON_SIZE)
                .shrink_by(0.0)
                .role("image")
                .pixels_fit(pixels, SurfaceFit::Fit)
                .pixels_tint(tokens.fg_muted),
        );
    } else {
        slot = slot.child(
            text("⌕")
                .font(TextStyle::new(SEARCH_ICON_SIZE, 500.0))
                .color(tokens.fg_muted)
                .nowrap(),
        );
    }
    slot
}

pub(super) fn render_search_bar(
    query: &str,
    selection: QuerySelection,
    placeholder: &str,
    tokens: &ThemeTokens,
) -> El {
    let query_el = if query.is_empty() {
        row()
            .grow(1.0)
            .min_w(0.0)
            .items_center()
            .gap(1.0)
            .child(render_caret(tokens))
            .child(
                text(placeholder)
                    .key("launcher.query.placeholder")
                    .grow(1.0)
                    .min_w(0.0)
                    .font(TextStyle::new(16.0, 400.0))
                    .color(tokens.fg_muted)
                    .nowrap()
                    .truncate(),
            )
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
                        .py(1.0)
                        .radius(4.0)
                        .fill(tokens.accent.alpha(0.32))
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
                let (before, after) = caret_query_window(query, split_at);
                let mut content = row()
                    .key("launcher.query.text")
                    .grow(1.0)
                    .min_w(0.0)
                    .clip_rounded(0.0)
                    .items_center();
                if !before.is_empty() {
                    content = content.child(
                        text(before.as_ref())
                            .min_w(0.0)
                            .shrink()
                            .font(TextStyle::new(16.0, 400.0))
                            .color(tokens.fg)
                            .nowrap()
                            .truncate(),
                    );
                }
                content = content.child(render_caret(tokens));
                if !after.is_empty() {
                    content = content.child(
                        text(after.as_ref())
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
        .child(search_icon(tokens))
        .child(query_el)
}

#[allow(clippy::too_many_arguments)]
fn render_results(
    query: &str,
    results: &[LauncherRow],
    selected: usize,
    confirming: Option<BuiltInCommand>,
    prefs: Option<&LauncherPrefsStore>,
    now_secs: u64,
    utc_offset_secs: i32,
    tokens: &ThemeTokens,
    icons: &BTreeMap<String, Pixels>,
    on_activate: Option<&ActivateRowFn>,
) -> El {
    if results.is_empty() {
        return empty_state(tokens, "No matching results").key("launcher.empty");
    }

    let mut body = col().key("launcher.results").w_full();
    let mut calc_item = None;
    let mut meeting_item: Option<(usize, &CalendarEvent)> = None;
    let mut app_items: Vec<(usize, &AppEntry)> = Vec::new();
    let mut cmd_items: Vec<(usize, BuiltInCommand)> = Vec::new();

    for (idx, item) in results.iter().enumerate() {
        match item {
            LauncherRow::Math(math_res) => calc_item = Some((idx, math_res)),
            LauncherRow::Meeting(ev) => meeting_item = Some((idx, ev)),
            LauncherRow::App(app) => app_items.push((idx, app)),
            LauncherRow::Command(cmd) => cmd_items.push((idx, *cmd)),
        }
    }

    let expr = query.trim();
    let mut wrote_section = false;

    if let Some((idx, ev)) = meeting_item {
        let m_row = subviews::render_meeting_row(
            ev,
            idx == selected,
            now_secs,
            utc_offset_secs,
            tokens,
            idx,
            on_activate,
        )
        .key(result_row_key(idx));
        body = body
            .child(inset(16.0, 4.0, [section_label(tokens, "Next Meeting")]).pt(10.0))
            .child(inset(8.0, 2.0, [m_row]).py(6.0));
        wrote_section = true;
    }

    if let Some((idx, math_res)) = calc_item {
        if wrote_section {
            body = body.child(inset(16.0, 0.0, [hairline(tokens)]));
        }
        let is_selected = idx == selected;
        let icon = match math_res.swatch_rgb {
            Some([r, g, b]) => el()
                .key("launcher.calc.swatch")
                .size(18.0, 18.0)
                .radius(5.0)
                .fill(Color::srgba_u8(r, g, b, 255))
                .border(1.0, tokens.border_subtle),
            None => render_badge("=", is_selected, false, tokens),
        };
        let trailing = (!expr.is_empty()).then(|| {
            text(expr)
                .font(TextStyle::new(11.0, 400.0).features("'tnum' 1"))
                .color(tokens.fg_muted)
                .nowrap()
                .truncate()
                .shrink_by(0.0)
                .max_w(CALC_META_MAX_WIDTH)
        });
        let calc_row = attach_activate(
            list_row_with_interactive(
                tokens,
                ListRowProps {
                    label: &math_res.display,
                    icon: Some(icon),
                    trailing,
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
            .child(inset(8.0, 2.0, [calc_row]).py(6.0));
        wrote_section = true;
    }

    if !app_items.is_empty() {
        if wrote_section {
            body = body.child(inset(16.0, 0.0, [hairline(tokens)]));
        }
        let app_heading = if expr.is_empty() {
            "Favorites & Recent"
        } else {
            "Applications"
        };
        let rows: Vec<El> = app_items
            .iter()
            .map(|&(idx, app)| {
                let row_key = result_row_key(idx);
                let is_selected = idx == selected;
                let is_fav = prefs.is_some_and(|p| p.is_favorite(&app.path));
                let icon = if let Some(pixels) = icons.get(&app.path) {
                    el().size(18.0, 18.0)
                        .radius(4.0)
                        .clip_rounded(4.0)
                        .pixels_fit(pixels, SurfaceFit::Fit)
                } else {
                    let monogram = app_monogram(&app.name);
                    render_badge(&monogram, is_selected, false, tokens)
                };
                let trailing = is_fav.then(|| {
                    text("★")
                        .font(TextStyle::new(11.0, 500.0))
                        .color(tokens.accent)
                        .nowrap()
                        .shrink_by(0.0)
                });
                attach_activate(
                    list_row_with_interactive(
                        tokens,
                        ListRowProps {
                            label: &app.name,
                            icon: Some(icon),
                            meta: Some("Application"),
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
            .child(inset(16.0, 4.0, [section_label(tokens, app_heading)]).pt(10.0))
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
                let mut row_el = attach_activate(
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
                );
                if is_confirming {
                    row_el = row_el
                        .fill(tokens.warn.alpha(0.18))
                        .border(1.0, tokens.warn.alpha(0.45));
                }
                row_el
            })
            .collect();

        body = body
            .child(inset(16.0, 4.0, [section_label(tokens, "Commands")]).pt(10.0))
            .child(inset(8.0, 2.0, rows).py(6.0));
    }

    results_scroll(body)
}

pub(super) fn launcher_surface(tokens: &ThemeTokens, sections: Vec<El>) -> El {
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

pub(super) fn results_scroll(body: El) -> El {
    col()
        .key("launcher.results.scroll")
        .w_full()
        .max_h(RESULTS_MAX_HEIGHT)
        .scroll(ScrollSpec::default())
        .child(body)
}

pub(super) fn inset(px: f32, gap: f32, children: impl IntoIterator<Item = El>) -> El {
    col().w_full().px(px).gap(gap).children(children)
}

pub(super) fn attach_activate(row_el: El, idx: usize, on_activate: Option<&ActivateRowFn>) -> El {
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

pub(super) fn render_badge(glyph: &str, selected: bool, warn: bool, tokens: &ThemeTokens) -> El {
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
