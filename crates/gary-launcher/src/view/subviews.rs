//! Inline Tinted Glass renderers for Emoji & Symbols, My Schedule, and Calculator History.

use gary_types::{CalendarEvent, CalendarSnapshot, PermissionState};
use gary_ui::{
    ActionHint, ListRowProps, ThemeTokens, action_footer, empty_state, hairline,
    list_row_with_interactive, section_label,
};
use rune::{Color, El, TextStyle, col, el, row, text};

use super::{
    ActivateRowFn, attach_activate, inset, launcher_surface, render_badge, render_search_bar,
    results_scroll,
};
use crate::calc_history::CalcHistoryStore;
use crate::emoji::{EMOJI_COLUMNS, EmojiPrefsStore, emoji_sections};
use crate::state::{QuerySelection, schedule_events};

const EMOJI_CELL_WIDTH: f32 = 64.0;
const EMOJI_CELL_HEIGHT: f32 = 52.0;

/// Renders the inline 8-column Emoji & Symbols grid view.
#[must_use]
pub fn render_emoji_view(
    query: &str,
    selection: QuerySelection,
    selected: usize,
    prefs: &EmojiPrefsStore,
    tokens: &ThemeTokens,
    on_activate: Option<&ActivateRowFn>,
) -> El {
    let tone_pill = el()
        .key("launcher.emoji.tone")
        .px(8.0)
        .h(24.0)
        .radius(6.0)
        .fill(tokens.hover)
        .border(1.0, tokens.border_subtle)
        .center()
        .child(
            text(format!(
                "{} {}",
                prefs.skin_tone.swatch(),
                prefs.skin_tone.label()
            ))
            .font(TextStyle::new(11.0, 500.0))
            .color(tokens.fg_secondary)
            .nowrap(),
        );
    let search_bar = row()
        .w_full()
        .items_center()
        .child(
            render_search_bar(query, selection, "Search emoji & symbols...", tokens)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(el().pr(12.0).child(tone_pill));

    let sections = emoji_sections(query, prefs);
    let mut flat_idx = 0usize;
    let mut selected_title = "Emoji & Symbols".to_owned();
    let mut body = col().key("launcher.emoji.grid").w_full().pb(8.0);

    if sections.is_empty() {
        body = body.child(empty_state(tokens, "No matching emoji").key("launcher.emoji.empty"));
    } else {
        for (sec_i, sec) in sections.iter().enumerate() {
            if sec_i > 0 {
                body = body.child(inset(16.0, 0.0, [hairline(tokens)]));
            }
            body = body.child(inset(16.0, 4.0, [section_label(tokens, &sec.title)]).pt(10.0));
            let mut grid_rows = col().w_full().px(14.0).gap(2.0);
            for chunk in sec.items.chunks(EMOJI_COLUMNS) {
                let mut line = row().w_full().gap(2.0);
                for item in chunk {
                    let idx = flat_idx;
                    flat_idx += 1;
                    let is_sel = idx == selected;
                    if is_sel {
                        selected_title = item.title.clone();
                    }
                    let cell = attach_activate(
                        el().key(format!("launcher.sub.row.{idx}"))
                            .size(EMOJI_CELL_WIDTH, EMOJI_CELL_HEIGHT)
                            .radius(8.0)
                            .fill(if is_sel {
                                tokens.accent.alpha(0.24)
                            } else {
                                Color::TRANSPARENT
                            })
                            .border(
                                1.0,
                                if is_sel {
                                    tokens.accent.alpha(0.65)
                                } else {
                                    Color::TRANSPARENT
                                },
                            )
                            .center()
                            .child(
                                text(&item.display_symbol)
                                    .font(TextStyle::new(26.0, 400.0))
                                    .nowrap(),
                            ),
                        idx,
                        on_activate,
                    );
                    line = line.child(cell);
                }
                grid_rows = grid_rows.child(line);
            }
            body = body.child(grid_rows);
        }
    }

    let hints = [
        ActionHint::new("↩", "Paste"),
        ActionHint::new("⌘↩", "Copy"),
        ActionHint::new("⌘⇧P", "Pin"),
        ActionHint::new("⌘T", "Tone"),
        ActionHint::new("Esc", "Back"),
    ];
    let mut hints_row = row().gap(8.0).items_center().shrink_by(0.0);
    for hint in hints {
        hints_row = hints_row.child(
            row()
                .gap(4.0)
                .items_center()
                .child(gary_ui::kbd(tokens, hint.key))
                .child(
                    text(hint.label)
                        .font(TextStyle::new(11.0, 500.0))
                        .color(tokens.fg_muted)
                        .nowrap(),
                ),
        );
    }
    let footer = row()
        .w_full()
        .h(32.0)
        .px(16.0)
        .items_center()
        .gap(10.0)
        .child(
            text(selected_title)
                .key("launcher.emoji.selected_name")
                .grow(1.0)
                .min_w(0.0)
                .font(TextStyle::new(11.5, 500.0))
                .color(tokens.fg_secondary)
                .nowrap()
                .truncate(),
        )
        .child(hints_row);

    let sections_el = vec![
        search_bar,
        hairline(tokens).key("launcher.search.hairline"),
        results_scroll(body),
        hairline(tokens),
        footer,
    ];
    launcher_surface(tokens, sections_el)
}

/// Renders the inline `My Schedule` view (or a grant-access card when Calendar is denied).
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn render_schedule_view(
    query: &str,
    selection: QuerySelection,
    selected: usize,
    calendar: &CalendarSnapshot,
    now_secs: u64,
    utc_offset_secs: i32,
    tokens: &ThemeTokens,
    on_activate: Option<&ActivateRowFn>,
) -> El {
    let mut sections = vec![
        render_search_bar(query, selection, "Filter upcoming meetings...", tokens),
        hairline(tokens).key("launcher.search.hairline"),
    ];
    if calendar.permission != PermissionState::Granted {
        let btn = el()
            .key("launcher.schedule.grant")
            .px(14.0)
            .h(32.0)
            .radius(8.0)
            .fill(tokens.accent.alpha(0.20))
            .border(1.0, tokens.accent.alpha(0.55))
            .center()
            .child(
                text("Grant Calendar Access")
                    .font(TextStyle::new(12.5, 600.0))
                    .color(tokens.fg)
                    .nowrap(),
            );
        let prompt = attach_activate(
            col()
                .w_full()
                .py(28.0)
                .px(24.0)
                .gap(10.0)
                .items_center()
                .child(
                    text("Calendar access is required to show your upcoming meetings.")
                        .font(TextStyle::new(12.5, 400.0))
                        .color(tokens.fg_secondary)
                        .nowrap(),
                )
                .child(btn),
            0,
            on_activate,
        );
        sections.push(prompt);
        sections.push(action_footer(
            tokens,
            &[
                ActionHint::new("↩", "Grant Access"),
                ActionHint::new("Esc", "Back"),
            ],
        ));
    } else {
        let list = schedule_events(&calendar.events, query, now_secs);
        let body = if list.is_empty() {
            empty_state(tokens, "No upcoming meetings").key("launcher.schedule.empty")
        } else {
            let mut rows_col = col().key("launcher.schedule.list").w_full().py(6.0);
            rows_col =
                rows_col.child(inset(16.0, 4.0, [section_label(tokens, "Upcoming")]).pt(4.0));
            let mut list_items = col().w_full().px(8.0).gap(2.0);
            for (idx, ev) in list.iter().enumerate() {
                let row_el = render_meeting_row(
                    ev,
                    idx == selected,
                    now_secs,
                    utc_offset_secs,
                    tokens,
                    idx,
                    on_activate,
                );
                list_items = list_items.child(row_el);
            }
            rows_col.child(list_items)
        };
        sections.push(results_scroll(body));
        sections.push(action_footer(
            tokens,
            &[
                ActionHint::new("↑↓", "Navigate"),
                ActionHint::new("↩", "Join / Open"),
                ActionHint::new("⌘C", "Copy Link"),
                ActionHint::new("Esc", "Back"),
            ],
        ));
    }

    launcher_surface(tokens, sections)
}

/// Renders the inline 90-day Calculator History view.
#[must_use]
pub fn render_calc_history_view(
    query: &str,
    selection: QuerySelection,
    selected: usize,
    history: &CalcHistoryStore,
    tokens: &ThemeTokens,
    on_activate: Option<&ActivateRowFn>,
) -> El {
    let entries = history.filter(query);
    let body = if entries.is_empty() {
        empty_state(tokens, "No saved calculations").key("launcher.history.empty")
    } else {
        let mut items = col().w_full().px(8.0).gap(2.0);
        for (idx, entry) in entries.iter().enumerate() {
            let is_sel = idx == selected;
            let key = format!("launcher.sub.row.{idx}");
            let r = attach_activate(
                list_row_with_interactive(
                    tokens,
                    ListRowProps {
                        label: &entry.display,
                        icon: Some(render_badge("=", is_sel, false, tokens)),
                        meta: Some(&entry.query),
                        selected: is_sel,
                        key: Some(&key),
                        ..ListRowProps::default()
                    },
                    true,
                ),
                idx,
                on_activate,
            );
            items = items.child(r);
        }
        col()
            .key("launcher.history.list")
            .w_full()
            .py(6.0)
            .child(inset(16.0, 4.0, [section_label(tokens, "Calculator History")]).pt(4.0))
            .child(items)
    };
    let sections = vec![
        render_search_bar(query, selection, "Search calculator history...", tokens),
        hairline(tokens).key("launcher.search.hairline"),
        results_scroll(body),
        action_footer(
            tokens,
            &[
                ActionHint::new("↩", "Copy"),
                ActionHint::new("⌘↩", "Paste"),
                ActionHint::new("⌘D", "Delete"),
                ActionHint::new("Esc", "Back"),
            ],
        ),
    ];
    launcher_surface(tokens, sections)
}

/// Renders one calendar meeting row with color dot, countdown/time, and optional `Join` pill.
pub(super) fn render_meeting_row(
    ev: &CalendarEvent,
    is_selected: bool,
    now_secs: u64,
    utc_offset_secs: i32,
    tokens: &ThemeTokens,
    idx: usize,
    on_activate: Option<&ActivateRowFn>,
) -> El {
    let dot_color = match ev.calendar_color {
        Some([r, g, b]) => Color::srgba_u8(r, g, b, 255),
        None => tokens.accent,
    };
    let icon = el()
        .size(18.0, 18.0)
        .center()
        .child(el().size(8.0, 8.0).radius(9999.0).fill(dot_color));
    let time_label = format_meeting_meta(ev, now_secs, utc_offset_secs);
    let trailing = ev.meeting_url.as_ref().map(|_| {
        el().px(7.0)
            .h(18.0)
            .radius(5.0)
            .fill(tokens.accent.alpha(0.20))
            .border(1.0, tokens.accent.alpha(0.45))
            .center()
            .child(
                text("Join")
                    .font(TextStyle::new(10.0, 600.0))
                    .color(tokens.accent)
                    .nowrap(),
            )
    });
    let key = format!("launcher.sub.row.{idx}");
    attach_activate(
        list_row_with_interactive(
            tokens,
            ListRowProps {
                label: &ev.title,
                icon: Some(icon),
                meta: Some(&time_label),
                trailing,
                selected: is_selected,
                key: Some(&key),
                ..ListRowProps::default()
            },
            true,
        ),
        idx,
        on_activate,
    )
}

fn format_meeting_meta(ev: &CalendarEvent, now_secs: u64, utc_offset_secs: i32) -> String {
    if ev.all_day {
        return "All day".to_owned();
    }
    let now = now_secs as i64;
    let start_local = ev.start_unix.saturating_add(i64::from(utc_offset_secs));
    let tod = start_local.rem_euclid(86_400);
    let hh = tod / 3_600;
    let mm = (tod % 3_600) / 60;
    if ev.start_unix <= now && now < ev.end_unix {
        let left_m = ((ev.end_unix - now) / 60).max(1);
        format!("Now · {left_m}m left")
    } else {
        let diff_m = ((ev.start_unix - now) / 60).max(0);
        if diff_m < 60 {
            format!("In {diff_m}m · {hh:02}:{mm:02}")
        } else {
            format!("{hh:02}:{mm:02}")
        }
    }
}
