//! Built-in `gary.clock` plugin: menu bar date/time display and monthly calendar panel with today's events.

use gary_plugin_sdk::{
    Align, CalendarEvent, CalendarSnapshot, CapabilityName, ClockSnapshot, Effect, GaryPlugin,
    Icon, IconButton, Input, InvariantViolation, Justify, Label, ListRow, MenuBarItem, Never,
    PermissionState, PluginPresence, Stack, Surface, SurfaceEvent, Tone, TopicCapability, Topics,
    Ui, Weight,
};

const CLOCK_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Clock) {
    Some(cap) => cap,
    None => panic!("clock publishes a topic"),
};

const CALENDAR_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Calendar) {
    Some(cap) => cap,
    None => panic!("calendar publishes a topic"),
};

const MIN_OFFSET_MONTHS: i32 = -1200;
const MAX_OFFSET_MONTHS: i32 = 1200;
const SECS_PER_DAY: i64 = 86_400;
const DAYS_IN_ERA: i64 = 146_097;
const EPOCH_SHIFT_DAYS: i64 = 719_468;
const PANEL_WIDTH: f32 = 256.0;
const CELL_WIDTH: f32 = 30.0;
const EVENTS_MAX_HEIGHT: f32 = 156.0;
const WEEKDAY_HEADERS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];

/// Explicit month-navigation state for [`ClockPlugin`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClockState {
    #[default]
    CurrentMonth,
    OffsetMonths(i32),
}

/// UI actions emitted by [`ClockPlugin`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClockEvent {
    TogglePanel,
    PrevMonth,
    NextMonth,
    JumpToday,
    RequestCalendarAccess,
    OpenEvent(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CivilDate {
    year: i64,
    month: u8,
    day: u8,
    /// Monday = 0 through Sunday = 6.
    weekday: u8,
}

/// Menu bar date/time item and interactive monthly calendar panel.
pub struct ClockPlugin;

impl GaryPlugin for ClockPlugin {
    type State = ClockState;
    type Event = ClockEvent;
    type Timer = Never;

    const ID: &'static str = "gary.clock";
    const NAME: &'static str = "Clock";
    const CAPABILITIES: &'static [CapabilityName] = &[CapabilityName::Calendar];
    const SUBSCRIBES: &'static [TopicCapability] = &[CLOCK_TOPIC, CALENDAR_TOPIC];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (ClockState::CurrentMonth, Vec::new())
    }

    fn check_invariants(state: &Self::State) -> Result<(), InvariantViolation> {
        match *state {
            ClockState::CurrentMonth => Ok(()),
            ClockState::OffsetMonths(offset)
                if offset != 0 && (MIN_OFFSET_MONTHS..=MAX_OFFSET_MONTHS).contains(&offset) =>
            {
                Ok(())
            }
            ClockState::OffsetMonths(offset) => Err(InvariantViolation::new(
                "ClockState",
                format!(
                    "offset {offset} must be non-zero and in {MIN_OFFSET_MONTHS}..={MAX_OFFSET_MONTHS}"
                ),
            )),
        }
    }

    fn step(
        state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        match input {
            Input::Action(ClockEvent::TogglePanel) => {
                (state, vec![Effect::SurfaceToggle(Surface::Panel)])
            }
            Input::Action(ClockEvent::PrevMonth) => (
                state_for_offset(current_offset(state).saturating_sub(1)),
                Vec::new(),
            ),
            Input::Action(ClockEvent::NextMonth) => (
                state_for_offset(current_offset(state).saturating_add(1)),
                Vec::new(),
            ),
            Input::Action(ClockEvent::JumpToday) => (ClockState::CurrentMonth, Vec::new()),
            Input::Action(ClockEvent::RequestCalendarAccess) => {
                (state, vec![Effect::CalendarRequestAccess])
            }
            Input::Action(ClockEvent::OpenEvent(url)) => (
                state,
                vec![
                    Effect::SurfaceHide(Surface::Panel),
                    Effect::CalendarOpenUrl(url),
                ],
            ),
            Input::Surface(SurfaceEvent::Closed(Surface::Panel)) => {
                (ClockState::CurrentMonth, Vec::new())
            }
            Input::Surface(
                SurfaceEvent::Opened(_) | SurfaceEvent::Closed(Surface::MenuBarItem | Surface::Osd),
            )
            | Input::Topic(_)
            | Input::AsyncCompleted { .. }
            | Input::MediaKey(_) => (state, Vec::new()),
            Input::TimerFired(timer) => match timer {},
        }
    }

    fn render(state: &Self::State, surface: Surface, topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                let Some(snap) = topics.clock.as_ref() else {
                    return;
                };
                ui.menu_bar_item(
                    MenuBarItem::new("Clock").on_press(ClockEvent::TogglePanel),
                    |ui| {
                        ui.label(
                            Label::new(format_bar_text(snap))
                                .size(12.5)
                                .tabular()
                                .tone(Tone::Fg),
                        );
                    },
                );
            }
            Surface::Panel => {
                ui.panel(PANEL_WIDTH, |ui| {
                    let Some(snap) = topics.clock.as_ref() else {
                        ui.empty_state(Icon::Clock, "Clock unavailable");
                        return;
                    };
                    let today = local_date(snap);
                    let offset = current_offset(*state);
                    let (year, month) = shift_year_month(today.year, today.month, offset);
                    render_header(ui, year, month, offset != 0);
                    render_calendar_grid(ui, year, month, today);
                    if let Some(calendar) = topics.calendar.as_ref() {
                        render_today_events(ui, calendar, snap, today);
                    }
                });
            }
            Surface::Osd => {}
        }
    }
}

fn render_header(ui: &mut Ui<ClockEvent>, year: i64, month: u8, show_today: bool) {
    let title = format_month_title(year, month);
    ui.panel_header_with(title, |ui| {
        ui.row(Stack::gap(4.0).align(Align::Center), |ui| {
            if show_today {
                ui.icon_button(
                    IconButton::new(Icon::RotateCcw, "Today")
                        .size(24.0)
                        .icon_size(12.5)
                        .on_press(ClockEvent::JumpToday),
                );
            }
            ui.icon_button(
                IconButton::new(Icon::ChevronLeft, "Previous month")
                    .size(24.0)
                    .icon_size(12.5)
                    .on_press(ClockEvent::PrevMonth),
            );
            ui.icon_button(
                IconButton::new(Icon::ChevronRight, "Next month")
                    .size(24.0)
                    .icon_size(12.5)
                    .on_press(ClockEvent::NextMonth),
            );
        });
    });
}

fn render_calendar_grid(ui: &mut Ui<ClockEvent>, year: i64, month: u8, today: CivilDate) {
    let first_day = days_from_civil(year, month, 1);
    let leading = i64::from(weekday_of_day(first_day));
    let grid_start = first_day.saturating_sub(leading);

    ui.col(Stack::gap(6.0), |ui| {
        ui.row(
            Stack::gap(0.0)
                .align(Align::Center)
                .justify(Justify::Between),
            |ui| {
                for header in WEEKDAY_HEADERS {
                    ui.label(
                        Label::new(header)
                            .size(11.5)
                            .weight(Weight::Medium)
                            .tone(Tone::FgMuted)
                            .width(CELL_WIDTH)
                            .align(Align::Center),
                    );
                }
            },
        );
        for week in 0..6i64 {
            ui.row(
                Stack::gap(0.0)
                    .align(Align::Center)
                    .justify(Justify::Between),
                |ui| {
                    for dow in 0..7i64 {
                        let cell_days = grid_start.saturating_add(week * 7 + dow);
                        let cell = civil_from_days(cell_days);
                        let in_month = cell.year == year && cell.month == month;
                        let is_today = cell.year == today.year
                            && cell.month == today.month
                            && cell.day == today.day;
                        let (tone, weight) = if is_today {
                            (Tone::Fg, Weight::Semibold)
                        } else if !in_month {
                            (Tone::FgFaint, Weight::Regular)
                        } else if dow >= 5 {
                            (Tone::FgSecondary, Weight::Regular)
                        } else {
                            (Tone::Fg, Weight::Regular)
                        };
                        ui.label(
                            Label::new(cell.day.to_string())
                                .size(12.5)
                                .weight(weight)
                                .tone(tone)
                                .tabular()
                                .width(CELL_WIDTH)
                                .align(Align::Center)
                                .pill(is_today),
                        );
                    }
                },
            );
        }
    });
}

fn render_today_events(
    ui: &mut Ui<ClockEvent>,
    calendar: &CalendarSnapshot,
    snap: &ClockSnapshot,
    today: CivilDate,
) {
    ui.hairline();
    ui.col(Stack::gap(6.0), |ui| {
        ui.section_label("Today");
        if calendar.permission != PermissionState::Granted {
            ui.list_row(
                ListRow::new("Calendar access")
                    .icon(Icon::Clock)
                    .meta("Grant")
                    .on_press(ClockEvent::RequestCalendarAccess),
            );
            return;
        }

        let events = events_for_today(&calendar.events, today, snap.utc_offset_secs);
        if events.is_empty() {
            ui.text("No events today", 12.0, Tone::FgMuted);
            return;
        }

        ui.col_scrollable(Stack::gap(2.0), EVENTS_MAX_HEIGHT, |ui| {
            for ev in events {
                let ongoing = !ev.all_day && ev.start_unix <= snap.unix && snap.unix < ev.end_unix;
                let icon_tone = if ongoing {
                    Tone::Good
                } else if ev.meeting_url.is_some() {
                    Tone::Accent
                } else {
                    Tone::FgMuted
                };
                let meta = if ev.all_day {
                    "All day".to_owned()
                } else if ongoing {
                    "Now".to_owned()
                } else {
                    format_local_hhmm(ev.start_unix, snap.utc_offset_secs)
                };
                ui.list_row(
                    ListRow::new(&ev.title)
                        .icon(Icon::Dot)
                        .icon_tone(icon_tone)
                        .meta(meta)
                        .on_press(ClockEvent::OpenEvent(ev.open_url())),
                );
            }
        });
    });
}

fn events_for_today(
    events: &[CalendarEvent],
    today: CivilDate,
    utc_offset_secs: i32,
) -> Vec<&CalendarEvent> {
    let today_start = days_from_civil(today.year, today.month, today.day)
        .saturating_mul(SECS_PER_DAY)
        .saturating_sub(i64::from(utc_offset_secs));
    let tomorrow_start = today_start.saturating_add(SECS_PER_DAY);
    events
        .iter()
        .filter(|ev| ev.end_unix > today_start && ev.start_unix < tomorrow_start)
        .collect()
}

fn format_local_hhmm(unix: i64, utc_offset_secs: i32) -> String {
    let local = unix.saturating_add(i64::from(utc_offset_secs));
    let tod = local.rem_euclid(SECS_PER_DAY);
    format!("{:02}:{:02}", tod / 3_600, (tod % 3_600) / 60)
}

const fn state_for_offset(offset: i32) -> ClockState {
    let clamped = if offset < MIN_OFFSET_MONTHS {
        MIN_OFFSET_MONTHS
    } else if offset > MAX_OFFSET_MONTHS {
        MAX_OFFSET_MONTHS
    } else {
        offset
    };
    if clamped == 0 {
        ClockState::CurrentMonth
    } else {
        ClockState::OffsetMonths(clamped)
    }
}

const fn current_offset(state: ClockState) -> i32 {
    match state {
        ClockState::CurrentMonth => 0,
        ClockState::OffsetMonths(offset) => offset,
    }
}

const fn local_date(snap: &ClockSnapshot) -> CivilDate {
    let local_secs = snap.unix.saturating_add(snap.utc_offset_secs as i64);
    let days = local_secs.div_euclid(SECS_PER_DAY);
    civil_from_days(days)
}

const fn weekday_of_day(days_since_epoch: i64) -> u8 {
    // 1970-01-01 (day 0) was a Thursday (index 3 in Mon=0..Sun=6).
    days_since_epoch.saturating_add(3).rem_euclid(7) as u8
}

// Howard Hinnant's civil_from_days algorithm (proleptic Gregorian calendar).
const fn civil_from_days(days_since_epoch: i64) -> CivilDate {
    let z = days_since_epoch.saturating_add(EPOCH_SHIFT_DAYS);
    let era = z.div_euclid(DAYS_IN_ERA);
    let doe = z.rem_euclid(DAYS_IN_ERA);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe.saturating_add(era.saturating_mul(400));
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let year = if month <= 2 { y.saturating_add(1) } else { y };
    CivilDate {
        year,
        month,
        day,
        weekday: weekday_of_day(days_since_epoch),
    }
}

const fn days_from_civil(year: i64, month: u8, day: u8) -> i64 {
    let y = if month <= 2 {
        year.saturating_sub(1)
    } else {
        year
    };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = month as i64;
    let d = day as i64;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era.saturating_mul(DAYS_IN_ERA)
        .saturating_add(doe)
        .saturating_sub(EPOCH_SHIFT_DAYS)
}

const fn shift_year_month(year: i64, month: u8, offset_months: i32) -> (i64, u8) {
    let total = year
        .saturating_mul(12)
        .saturating_add((month as i64).saturating_sub(1))
        .saturating_add(offset_months as i64);
    let next_year = total.div_euclid(12);
    let next_month = total.rem_euclid(12) as u8 + 1;
    (next_year, next_month)
}

const fn weekday_short(weekday: u8) -> &'static str {
    match weekday {
        0 => "Mon",
        1 => "Tue",
        2 => "Wed",
        3 => "Thu",
        4 => "Fri",
        5 => "Sat",
        _ => "Sun",
    }
}

const fn month_short(month: u8) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    }
}

const fn month_name(month: u8) -> &'static str {
    match month {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        _ => "December",
    }
}

fn format_bar_text(snap: &ClockSnapshot) -> String {
    let date = local_date(snap);
    let hour = snap.hour.rem_euclid(24);
    let minute = snap.minute.rem_euclid(60);
    format!(
        "{} {} {}  {hour:02}:{minute:02}",
        weekday_short(date.weekday),
        date.day,
        month_short(date.month),
    )
}

fn format_month_title(year: i64, month: u8) -> String {
    format!("{} {year}", month_name(month))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use gary_plugin_sdk::testing::Harness;
    use gary_plugin_sdk::{HostEffect, TopicPayload, UiEvent, UiNode};
    use tear_pbt::prelude::*;

    fn is_leap_year(year: i64) -> bool {
        (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
    }

    fn days_in_month(year: i64, month: u8) -> u8 {
        match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if is_leap_year(year) => 29,
            _ => 28,
        }
    }

    fn make_snap(unix: i64, utc_offset_secs: i32, hour: i64, minute: i64) -> ClockSnapshot {
        let formatted: Arc<str> = Arc::from(format!("{hour:02}:{minute:02}"));
        ClockSnapshot {
            unix,
            hour,
            minute,
            second: 0,
            utc_offset_secs,
            text: Arc::clone(&formatted),
            formatted,
        }
    }

    fn find_icon_button(tree: &UiNode, label: &str) -> Option<gary_plugin_sdk::ActionId> {
        tree.find_map(&mut |n| {
            if let UiNode::IconButton(btn) = n
                && btn.label == label
            {
                btn.on_press
            } else {
                None
            }
        })
    }

    #[derive(Clone, Copy, Debug)]
    enum Step {
        TogglePanel,
        PrevMonth,
        NextMonth,
        JumpToday,
        ClosePanel,
    }

    #[tear_pbt::test]
    fn civil_date_roundtrips_and_wraps_months_and_leap_years() {
        let days_gen = gens::one_of([
            gens::i64_range(-100_000..=100_000),
            gens::constant(0),
            gens::constant(days_from_civil(2000, 2, 29)),
            gens::constant(days_from_civil(2024, 2, 29)),
            gens::constant(days_from_civil(2025, 2, 28)),
            gens::constant(days_from_civil(2026, 11, 1)),
            gens::constant(days_from_civil(2026, 11, 23)),
            gens::constant(days_from_civil(2100, 2, 28)),
            gens::constant(days_from_civil(2400, 2, 29)),
        ]);
        let offset_gen = gens::i32_range(-1_300..=1_300);

        property(
            gens::tuple((days_gen, offset_gen)),
            |_cx, (days, offset)| {
                let d = civil_from_days(days);
                prop_assert!((1..=12).contains(&d.month));
                prop_assert!((1..=days_in_month(d.year, d.month)).contains(&d.day));
                prop_assert!(d.weekday < 7);
                prop_assert_eq!(days_from_civil(d.year, d.month, d.day), days);

                let next = civil_from_days(days + 1);
                prop_assert_eq!(next.weekday, (d.weekday + 1) % 7);

                let (y2, m2) = shift_year_month(d.year, d.month, offset);
                prop_assert!((1..=12).contains(&m2));
                prop_assert_eq!(shift_year_month(y2, m2, -offset), (d.year, d.month));

                // Dec + 1 wraps to Jan of next year; Jan - 1 wraps to Dec of prior year.
                prop_assert_eq!(shift_year_month(d.year, 12, 1), (d.year + 1, 1));
                prop_assert_eq!(shift_year_month(d.year, 1, -1), (d.year - 1, 12));

                // Leap year boundary check.
                if d.year == 2024 && d.month == 2 && d.day == 29 {
                    prop_assert_eq!((next.year, next.month, next.day), (2024, 3, 1));
                }
                if d.year == 2025 && d.month == 2 && d.day == 28 {
                    prop_assert_eq!((next.year, next.month, next.day), (2025, 3, 1));
                }
                if d.year == 2026 && d.month == 11 && d.day == 23 {
                    prop_assert_eq!(d.weekday, 0);
                }
                if d.year == 2026 && d.month == 11 && d.day == 1 {
                    prop_assert_eq!(d.weekday, 6);
                }
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn bar_text_panel_grid_and_state_machine_hold() {
        let day_gen = gens::one_of([
            gens::i64_range(-20_000..=30_000),
            gens::constant(days_from_civil(2026, 11, 23)),
            gens::constant(days_from_civil(2024, 2, 29)),
            gens::constant(days_from_civil(2026, 12, 31)),
            gens::constant(days_from_civil(2026, 1, 1)),
        ]);
        let utc_offset_gen = gens::constant_from([-43_200, -18_000, 0, 3_600, 32_400, 50_400]);
        let hour_gen = gens::i64_range(-5..=29);
        let minute_gen = gens::i64_range(-5..=65);
        let step_gen = gens::constant_from([
            Step::TogglePanel,
            Step::PrevMonth,
            Step::NextMonth,
            Step::JumpToday,
            Step::ClosePanel,
        ]);
        let steps_gen = gens::vec(step_gen, 0..=20);

        property(
            gens::tuple((day_gen, utc_offset_gen, hour_gen, minute_gen, steps_gen)),
            |_cx, (day, utc_offset_secs, hour, minute, steps)| {
                let mut h = Harness::<ClockPlugin>::new();
                prop_assert_eq!(h.render(Surface::MenuBarItem), None);
                let empty_panel = h.render(Surface::Panel).expect("panel renders");
                let has_unavailable = empty_panel
                    .find_map(&mut |n| {
                        if let UiNode::EmptyState(e) = n {
                            Some(e.message == "Clock unavailable")
                        } else {
                            None
                        }
                    })
                    .unwrap_or(false);
                prop_assert!(has_unavailable);

                let unix = day * SECS_PER_DAY;
                let snap = make_snap(unix, utc_offset_secs, hour, minute);
                h.try_topic(TopicPayload::Clock(snap.clone()))
                    .expect("clock topic");

                let bar = h.render(Surface::MenuBarItem).expect("bar renders");
                let expected_bar = format_bar_text(&snap);
                let actual_bar = bar.find_map(&mut |n| {
                    if let UiNode::Label(l) = n {
                        Some((l.text.clone(), l.tabular))
                    } else {
                        None
                    }
                });
                prop_assert_eq!(actual_bar, Some((expected_bar, true)));

                let bar_press = bar
                    .find_map(&mut |n| {
                        if let UiNode::MenuBarItem(item) = n {
                            item.on_press
                        } else {
                            None
                        }
                    })
                    .expect("bar press");

                let today = local_date(&snap);
                let mut expected_offset: i32 = 0;

                for step in steps {
                    let panel = h.render(Surface::Panel).expect("panel renders");
                    let (exp_y, exp_m) = shift_year_month(today.year, today.month, expected_offset);
                    let exp_title = format_month_title(exp_y, exp_m);
                    let actual_title = panel.find_map(&mut |n| {
                        if let UiNode::PanelHeader(hdr) = n {
                            Some(hdr.title.clone())
                        } else {
                            None
                        }
                    });
                    prop_assert_eq!(actual_title, Some(exp_title));

                    let today_btn = find_icon_button(&panel, "Today");
                    prop_assert_eq!(today_btn.is_some(), expected_offset != 0);

                    let mut labels = Vec::new();
                    panel.find_map(&mut |n| -> Option<()> {
                        if let UiNode::Label(l) = n {
                            labels.push((l.text.clone(), l.tone, l.weight));
                        }
                        None
                    });
                    // 7 weekday headers + 42 calendar day cells.
                    prop_assert_eq!(labels.len(), 7 + 42);
                    let headers: Vec<&str> =
                        labels.iter().take(7).map(|(t, _, _)| t.as_str()).collect();
                    prop_assert_eq!(headers.as_slice(), WEEKDAY_HEADERS.as_slice());

                    let first_day = days_from_civil(exp_y, exp_m, 1);
                    let grid_start = first_day - i64::from(weekday_of_day(first_day));
                    for (idx, (text, tone, weight)) in labels.iter().skip(7).enumerate() {
                        let cell = civil_from_days(grid_start + idx as i64);
                        prop_assert_eq!(text, &cell.day.to_string());
                        let in_month = cell.year == exp_y && cell.month == exp_m;
                        let is_today = cell.year == today.year
                            && cell.month == today.month
                            && cell.day == today.day;
                        if is_today {
                            prop_assert_eq!(*tone, Some(Tone::Fg));
                            prop_assert_eq!(*weight, Some(Weight::Semibold));
                        } else if !in_month {
                            prop_assert_eq!(*tone, Some(Tone::FgFaint));
                        } else if idx % 7 >= 5 {
                            prop_assert_eq!(*tone, Some(Tone::FgSecondary));
                        } else {
                            prop_assert_eq!(*tone, Some(Tone::Fg));
                        }
                    }

                    let prev_btn = find_icon_button(&panel, "Previous month").expect("prev btn");
                    let next_btn = find_icon_button(&panel, "Next month").expect("next btn");

                    match step {
                        Step::TogglePanel => {
                            h.dispatch_ui(UiEvent::Press(bar_press));
                            h.observe(&[HostEffect::SurfaceToggle(Surface::Panel)]);
                        }
                        Step::PrevMonth => {
                            expected_offset =
                                expected_offset.saturating_sub(1).max(MIN_OFFSET_MONTHS);
                            h.dispatch_ui(UiEvent::Press(prev_btn));
                            h.observe(&[]);
                        }
                        Step::NextMonth => {
                            expected_offset =
                                expected_offset.saturating_add(1).min(MAX_OFFSET_MONTHS);
                            h.dispatch_ui(UiEvent::Press(next_btn));
                            h.observe(&[]);
                        }
                        Step::JumpToday => {
                            if let Some(btn) = today_btn {
                                expected_offset = 0;
                                h.dispatch_ui(UiEvent::Press(btn));
                            } else {
                                expected_offset = 0;
                                h.try_send(Input::Action(ClockEvent::JumpToday))
                                    .expect("jump today");
                            }
                            h.observe(&[]);
                        }
                        Step::ClosePanel => {
                            expected_offset = 0;
                            h.try_surface(SurfaceEvent::Closed(Surface::Panel))
                                .expect("close panel");
                            h.observe(&[]);
                        }
                    }

                    prop_assert_eq!(h.state(), &state_for_offset(expected_offset));
                    prop_assert!(h.check_invariants().is_ok());
                }
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn today_events_handle_permission_filtering_and_open_url() {
        property(gens::constant(()), |_cx, ()| {
            let mut h = Harness::<ClockPlugin>::new();
            // 2026-11-23 14:49 UTC (Monday)
            let now_unix = 1_795_445_340i64;
            h.try_topic(TopicPayload::Clock(make_snap(now_unix, 0, 14, 49)))
                .expect("clock topic");

            // Ungranted permission shows Calendar access prompt row.
            h.try_topic(TopicPayload::Calendar(Arc::new(CalendarSnapshot {
                permission: PermissionState::NotDetermined,
                events: Vec::new(),
            })))
            .expect("calendar ungranted");
            let panel = h.render(Surface::Panel).expect("panel");
            let grant_action = panel
                .find_map(&mut |n| {
                    if let UiNode::ListRow(r) = n
                        && r.label == "Calendar access"
                    {
                        r.on_press
                    } else {
                        None
                    }
                })
                .expect("grant row");
            h.dispatch_ui(UiEvent::Press(grant_action));
            h.observe(&[HostEffect::CalendarRequestAccess]);

            // Granted with no events renders empty state.
            h.try_topic(TopicPayload::Calendar(Arc::new(CalendarSnapshot {
                permission: PermissionState::Granted,
                events: Vec::new(),
            })))
            .expect("calendar empty");
            let empty_panel = h.render(Surface::Panel).expect("panel");
            let has_empty = empty_panel
                .find_map(&mut |n| {
                    if let UiNode::Label(l) = n
                        && l.text == "No events today"
                    {
                        Some(true)
                    } else {
                        None
                    }
                })
                .unwrap_or(false);
            prop_assert!(has_empty);

            // Granted with all-day, ongoing, upcoming, yesterday, and tomorrow events.
            let day_start = days_from_civil(2026, 11, 23) * SECS_PER_DAY;
            let events = vec![
                CalendarEvent {
                    id: "prev".to_owned(),
                    title: "Yesterday".to_owned(),
                    calendar_name: "Work".to_owned(),
                    calendar_color: None,
                    start_unix: day_start - 7_200,
                    end_unix: day_start - 3_600,
                    all_day: false,
                    location: None,
                    meeting_url: None,
                },
                CalendarEvent {
                    id: "allday".to_owned(),
                    title: "Sprint Planning".to_owned(),
                    calendar_name: "Work".to_owned(),
                    calendar_color: None,
                    start_unix: day_start,
                    end_unix: day_start + SECS_PER_DAY,
                    all_day: true,
                    location: None,
                    meeting_url: None,
                },
                CalendarEvent {
                    id: "now".to_owned(),
                    title: "Design Review".to_owned(),
                    calendar_name: "Work".to_owned(),
                    calendar_color: None,
                    start_unix: now_unix - 600,
                    end_unix: now_unix + 1_200,
                    all_day: false,
                    location: None,
                    meeting_url: Some("https://meet.google.com/abc-defg-hij".to_owned()),
                },
                CalendarEvent {
                    id: "later".to_owned(),
                    title: "1:1 Sync".to_owned(),
                    calendar_name: "Work".to_owned(),
                    calendar_color: None,
                    start_unix: day_start + 17 * 3_600 + 30 * 60,
                    end_unix: day_start + 18 * 3_600,
                    all_day: false,
                    location: None,
                    meeting_url: None,
                },
                CalendarEvent {
                    id: "next".to_owned(),
                    title: "Tomorrow".to_owned(),
                    calendar_name: "Work".to_owned(),
                    calendar_color: None,
                    start_unix: day_start + SECS_PER_DAY + 3_600,
                    end_unix: day_start + SECS_PER_DAY + 7_200,
                    all_day: false,
                    location: None,
                    meeting_url: None,
                },
            ];
            h.try_topic(TopicPayload::Calendar(Arc::new(CalendarSnapshot {
                permission: PermissionState::Granted,
                events,
            })))
            .expect("calendar events");
            let populated = h.render(Surface::Panel).expect("panel");
            let mut rows = Vec::new();
            populated.find_map(&mut |n| -> Option<()> {
                if let UiNode::ListRow(r) = n {
                    rows.push((r.label.clone(), r.meta.clone(), r.on_press));
                }
                None
            });
            let [r0, r1, r2] = rows.as_slice() else {
                prop_assert!(false, "expected 3 today rows, got {}", rows.len());
                return;
            };
            prop_assert_eq!(r0.0.as_str(), "Sprint Planning");
            prop_assert_eq!(r0.1.as_deref(), Some("All day"));
            prop_assert_eq!(r1.0.as_str(), "Design Review");
            prop_assert_eq!(r1.1.as_deref(), Some("Now"));
            prop_assert_eq!(r2.0.as_str(), "1:1 Sync");
            prop_assert_eq!(r2.1.as_deref(), Some("17:30"));

            let join_action = r1.2.expect("join action");
            h.dispatch_ui(UiEvent::Press(join_action));
            h.observe(&[
                HostEffect::SurfaceHide(Surface::Panel),
                HostEffect::CalendarOpenUrl("https://meet.google.com/abc-defg-hij".to_owned()),
            ]);
            prop_assert!(h.check_invariants().is_ok());
        })
        .check();
    }
}
