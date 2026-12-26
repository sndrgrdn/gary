//! Synchronous zero-wait Tear model for the built-in `gary.clock` plugin.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gary_core::Event;
use gary_protocol::Request;
use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{
    CalendarEvent, CalendarSnapshot, CapabilityName, ClockSnapshot, PermissionState, Platform,
    SurfaceAddress, Topic, TopicCapability, TopicPayload, WallTime,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::plugin_harness::PluginHarness;
use crate::ui_check::{PANEL_SHADOW_PAD, VisualOpts};

const CLOCK_ID: &str = "gary.clock";
const BAR_TARGET: &str = "builtin.bar";
const PANEL_TARGET: &str = "gary.clock:main";
const MIN_OFFSET_MONTHS: i32 = -1200;
const MAX_OFFSET_MONTHS: i32 = 1200;

static MATRIX_CHECKED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum ClockAction {
    PublishClock {
        unix: i64,
        hour: i64,
        minute: i64,
        utc_offset_secs: i32,
    },
    PublishCalendar {
        mode: CalendarMode,
    },
    ClickBar,
    ClickPrevMonth,
    ClickNextMonth,
    ClickToday,
    ClickGrantCalendar,
    ClickTodayEvent,
    EscapePanel,
    SetEnabled {
        enabled: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalendarMode {
    Ungranted,
    Empty,
    Populated,
}

fn sample_calendar(mode: CalendarMode, now_unix: i64) -> CalendarSnapshot {
    match mode {
        CalendarMode::Ungranted => CalendarSnapshot {
            permission: PermissionState::NotDetermined,
            events: Vec::new(),
        },
        CalendarMode::Empty => CalendarSnapshot {
            permission: PermissionState::Granted,
            events: Vec::new(),
        },
        CalendarMode::Populated => {
            let day_start = now_unix.div_euclid(86_400) * 86_400;
            CalendarSnapshot {
                permission: PermissionState::Granted,
                events: vec![
                    CalendarEvent {
                        id: "allday".to_owned(),
                        title: "Sprint Planning".to_owned(),
                        calendar_name: "Work".to_owned(),
                        calendar_color: None,
                        start_unix: day_start,
                        end_unix: day_start + 86_400,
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
                        id: "tomorrow".to_owned(),
                        title: "Tomorrow Sync".to_owned(),
                        calendar_name: "Work".to_owned(),
                        calendar_color: None,
                        start_unix: day_start + 86_400 + 3_600,
                        end_unix: day_start + 86_400 + 7_200,
                        all_day: false,
                        location: None,
                        meeting_url: None,
                    },
                ],
            }
        }
    }
}

fn shell_config_json(enabled: bool) -> String {
    if enabled {
        format!(r#"{{ "enabled": ["{CLOCK_ID}"], "bar": {{ "right": ["{CLOCK_ID}"] }} }}"#)
    } else {
        r#"{ "enabled": [] }"#.to_owned()
    }
}

fn expected_date(unix: i64, utc_offset_secs: i32) -> (i64, u8, u8, u8) {
    let days = unix
        .saturating_add(i64::from(utc_offset_secs))
        .div_euclid(86_400);
    let z = days.saturating_add(719_468);
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe.saturating_add(era.saturating_mul(400));
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let year = if month <= 2 { y.saturating_add(1) } else { y };
    let weekday = days.saturating_add(3).rem_euclid(7) as u8;
    (year, month, day, weekday)
}

fn shift_year_month(year: i64, month: u8, offset: i32) -> (i64, u8) {
    let total = year * 12 + i64::from(month - 1) + i64::from(offset);
    (total.div_euclid(12), total.rem_euclid(12) as u8 + 1)
}

fn expected_bar_text(snap: &ClockSnapshot) -> String {
    let (_, month, day, weekday) = expected_date(snap.unix, snap.utc_offset_secs);
    let wday = match weekday {
        0 => "Mon",
        1 => "Tue",
        2 => "Wed",
        3 => "Thu",
        4 => "Fri",
        5 => "Sat",
        _ => "Sun",
    };
    let mon = match month {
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
    };
    format!(
        "{wday} {day} {mon}  {:02}:{:02}",
        snap.hour.rem_euclid(24),
        snap.minute.rem_euclid(60),
    )
}

fn expected_month_title(snap: &ClockSnapshot, offset: i32) -> String {
    let (year, month, _, _) = expected_date(snap.unix, snap.utc_offset_secs);
    let (disp_year, disp_month) = shift_year_month(year, month, offset);
    let name = match disp_month {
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
    };
    format!("{name} {disp_year}")
}

pub struct ClockApp {
    harness: PluginHarness,
    fake: Arc<FakePlatform>,
    enabled: bool,
    panel_open: bool,
    offset_months: i32,
    clock: Option<ClockSnapshot>,
    calendar_mode: Option<CalendarMode>,
    calendar_ref_unix: Option<i64>,
}

impl ClockApp {
    fn open() -> Result<Self, Failure> {
        let fake = Arc::new(FakePlatform::new());
        let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
        let harness = PluginHarness::boot(
            "clock",
            &shell_config_json(true),
            platform,
            4545,
            |_| Ok(()),
        )?;
        let mut app = Self {
            harness,
            fake,
            enabled: true,
            panel_open: false,
            offset_months: 0,
            clock: None,
            calendar_mode: None,
            calendar_ref_unix: None,
        };
        if !MATRIX_CHECKED.load(Ordering::Relaxed) {
            app.check_visual_matrix()?;
            MATRIX_CHECKED.store(true, Ordering::Relaxed);
        }
        Ok(app)
    }

    fn check_visual_matrix(&mut self) -> Result<(), Failure> {
        let opts = VisualOpts::panel(PANEL_SHADOW_PAD);
        let _ = self.harness.check_surface_visuals(
            CLOCK_ID,
            "main",
            crate::ui_check::PANEL_VIEWPORT,
            &opts,
        )?;
        for (unix, hour, minute, offset) in [
            (1_795_445_340, 14, 49, 0),
            (1_709_197_500, 9, 5, 0),
            (1_798_759_800, 1, 30, 7_200),
        ] {
            let formatted: Arc<str> = Arc::from(format!("{hour:02}:{minute:02}"));
            self.publish_clock(ClockSnapshot {
                unix,
                hour,
                minute,
                second: 0,
                utc_offset_secs: offset,
                text: Arc::clone(&formatted),
                formatted,
            })?;
            let (_, _, day, _) = expected_date(unix, offset);
            let today_str = day.to_string();
            let elements =
                self.harness
                    .check_bar_and_panel_visuals(CLOCK_ID, Some("main"), &opts)?;
            let has_today_pill = elements.iter().any(|e| {
                !e.exiting
                    && e.text.as_deref() == Some(today_str.as_str())
                    && e.text_color.is_some_and(|c| {
                        let max = c.r.max(c.g).max(c.b);
                        let min = c.r.min(c.g).min(c.b);
                        (max - min) <= 0.12 && max >= 0.75
                    })
                    && e.parent
                        .and_then(|p| elements.get(p))
                        .is_some_and(|parent| {
                            !parent.exiting
                                && parent.effective_fill.is_some_and(|c| {
                                    let chroma = c.r.max(c.g).max(c.b) - c.r.min(c.g).min(c.b);
                                    c.a > 0.2 && chroma >= 0.25
                                })
                                && (parent.rect[3] - 22.0).abs() <= 2.0
                        })
            });
            if !has_today_pill {
                return Err(Failure::assert(
                    "clock-today-pill-high-contrast",
                    format!(
                        "expected bright high-contrast today numeral {today_str:?} inside accent pill"
                    ),
                ));
            }
        }
        // Check headless Rune rendering across all 3 Calendar states.
        let now_unix = 1_795_445_340i64;
        let formatted: Arc<str> = Arc::from("14:49");
        self.publish_clock(ClockSnapshot {
            unix: now_unix,
            hour: 14,
            minute: 49,
            second: 0,
            utc_offset_secs: 0,
            text: Arc::clone(&formatted),
            formatted,
        })?;
        for mode in [
            CalendarMode::Ungranted,
            CalendarMode::Empty,
            CalendarMode::Populated,
        ] {
            self.publish_calendar(sample_calendar(mode, now_unix))?;
            let _ = self
                .harness
                .check_bar_and_panel_visuals(CLOCK_ID, Some("main"), &opts)?;
        }
        self.fake.set_calendar_snapshot(CalendarSnapshot::default());
        drop(self.fake.take_mutations());
        Ok(())
    }

    fn publish_calendar(&mut self, snap: CalendarSnapshot) -> Result<(), Failure> {
        let tc = TopicCapability::try_new(CapabilityName::Calendar)
            .ok_or_else(|| Failure::assert("calendar-cap", "calendar capability has no topic"))?;
        self.fake.set_calendar_snapshot(snap.clone());
        self.harness.now_ms += 10;
        let now = self.harness.now();
        self.harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::Calendar(Arc::new(snap)),
            },
        );
        self.harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
        Ok(())
    }

    fn publish_clock(&mut self, snap: ClockSnapshot) -> Result<(), Failure> {
        let tc = TopicCapability::try_new(CapabilityName::Clock)
            .ok_or_else(|| Failure::assert("clock-cap", "clock capability has no topic"))?;
        self.harness.now_ms += 10;
        let now = self.harness.now();
        self.harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::Clock(snap),
            },
        );
        self.harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
        Ok(())
    }

    fn assert_bar_matches(&mut self) -> Result<(), Failure> {
        let elements = self.harness.bar_elements()?;
        let has_pill = elements
            .iter()
            .any(|el| el.get("label").and_then(Value::as_str) == Some("Clock"));
        let expect_pill = self.enabled && self.clock.is_some();
        if has_pill != expect_pill {
            return Err(Failure::mismatch("bar-pill", expect_pill, has_pill));
        }
        if let Some(snap) = self.clock.as_ref().filter(|_| self.enabled) {
            let expected = expected_bar_text(snap);
            let has_text = elements
                .iter()
                .any(|el| el.get("text").and_then(Value::as_str) == Some(expected.as_str()));
            if !has_text {
                return Err(Failure::assert(
                    "missing-bar-text",
                    format!("expected bar text {expected:?}"),
                ));
            }
        }
        Ok(())
    }

    fn assert_panel_matches(&mut self) -> Result<(), Failure> {
        if !self.enabled || !self.panel_open {
            return Ok(());
        }
        let elements = self.harness.surface_elements(PANEL_TARGET)?;
        match self.clock.as_ref() {
            Some(snap) => {
                let title = expected_month_title(snap, self.offset_months);
                let has_title = elements
                    .iter()
                    .any(|el| el.get("text").and_then(Value::as_str) == Some(title.as_str()));
                if !has_title {
                    return Err(Failure::assert(
                        "missing-month-title",
                        format!("expected month title {title:?}"),
                    ));
                }
                let has_today = elements
                    .iter()
                    .any(|el| el.get("label").and_then(Value::as_str) == Some("Today"));
                let expect_today = self.offset_months != 0;
                if has_today != expect_today {
                    return Err(Failure::mismatch("today-button", expect_today, has_today));
                }
                for label in ["Previous month", "Next month"] {
                    let has_btn = elements
                        .iter()
                        .any(|el| el.get("label").and_then(Value::as_str) == Some(label));
                    if !has_btn {
                        return Err(Failure::assert(
                            "missing-nav-button",
                            format!("expected button {label:?}"),
                        ));
                    }
                }
            }
            None => {
                let has_empty = elements
                    .iter()
                    .any(|el| el.get("text").and_then(Value::as_str) == Some("Clock unavailable"));
                if !has_empty {
                    return Err(Failure::assert(
                        "missing-empty-state",
                        "expected 'Clock unavailable' in panel",
                    ));
                }
            }
        }
        Ok(())
    }

    fn apply(&mut self, action: ClockAction) -> Result<Value, Failure> {
        match action {
            ClockAction::PublishClock {
                unix,
                hour,
                minute,
                utc_offset_secs,
            } => {
                let formatted: Arc<str> = Arc::from(format!(
                    "{:02}:{:02}",
                    hour.rem_euclid(24),
                    minute.rem_euclid(60)
                ));
                let snap = ClockSnapshot {
                    unix,
                    hour,
                    minute,
                    second: 0,
                    utc_offset_secs,
                    text: Arc::clone(&formatted),
                    formatted,
                };
                self.clock = Some(snap.clone());
                self.publish_clock(snap)?;
                self.assert_bar_matches()?;
                self.assert_panel_matches()?;
                Ok(json!({ "published": true }))
            }
            ClockAction::PublishCalendar { mode } => {
                let ref_unix = self.clock.as_ref().map_or(1_795_445_340, |c| c.unix);
                let snap = sample_calendar(mode, ref_unix);
                self.calendar_mode = Some(mode);
                self.calendar_ref_unix = Some(ref_unix);
                self.publish_calendar(snap)?;
                Ok(json!({ "calendar": true }))
            }
            ClockAction::ClickGrantCalendar => {
                drop(self.fake.take_mutations());
                let res = self
                    .harness
                    .click(PANEL_TARGET, "Calendar access".to_owned())?;
                Ok(res)
            }
            ClockAction::ClickTodayEvent => {
                drop(self.fake.take_mutations());
                let res = self
                    .harness
                    .click(PANEL_TARGET, "Design Review".to_owned())?;
                let event_on_today = self.calendar_ref_unix.zip(self.clock.as_ref()).is_some_and(
                    |(ref_unix, clock)| {
                        let (cy, cm, cd, _) = expected_date(clock.unix, clock.utc_offset_secs);
                        let (ey, em, ed, _) = expected_date(ref_unix, clock.utc_offset_secs);
                        (cy, cm, cd) == (ey, em, ed)
                    },
                );
                if self.enabled
                    && self.panel_open
                    && self.calendar_mode == Some(CalendarMode::Populated)
                    && event_on_today
                {
                    let muts = self.fake.take_mutations();
                    if !muts.iter().any(|m| {
                        matches!(
                            m,
                            FakeMutation::OpenUrl(u) if u == "https://meet.google.com/abc-defg-hij"
                        )
                    }) {
                        return Err(Failure::assert(
                            "clock-event-open-url",
                            format!("expected OpenUrl mutation, got {muts:?}"),
                        ));
                    }
                    self.panel_open = false;
                    self.offset_months = 0;
                }
                Ok(res)
            }
            ClockAction::ClickBar => {
                let res = self.harness.click(BAR_TARGET, "Clock".to_owned())?;
                if self.enabled && self.clock.is_some() {
                    self.panel_open = !self.panel_open;
                    if !self.panel_open {
                        self.offset_months = 0;
                    }
                    self.assert_panel_matches()?;
                }
                Ok(res)
            }
            ClockAction::ClickPrevMonth => {
                let res = self
                    .harness
                    .click(PANEL_TARGET, "Previous month".to_owned())?;
                if self.enabled && self.clock.is_some() {
                    self.offset_months =
                        self.offset_months.saturating_sub(1).max(MIN_OFFSET_MONTHS);
                    self.assert_panel_matches()?;
                }
                Ok(res)
            }
            ClockAction::ClickNextMonth => {
                let res = self.harness.click(PANEL_TARGET, "Next month".to_owned())?;
                if self.enabled && self.clock.is_some() {
                    self.offset_months =
                        self.offset_months.saturating_add(1).min(MAX_OFFSET_MONTHS);
                    self.assert_panel_matches()?;
                }
                Ok(res)
            }
            ClockAction::ClickToday => {
                let res = self.harness.click(PANEL_TARGET, "Today".to_owned())?;
                if self.enabled && self.clock.is_some() && self.offset_months != 0 {
                    self.offset_months = 0;
                    self.assert_panel_matches()?;
                }
                Ok(res)
            }
            ClockAction::EscapePanel => {
                let target = SurfaceAddress::parse(PANEL_TARGET)
                    .map_err(|e| Failure::assert("addr", e.to_string()))?;
                let res = self.harness.ipc(Request::Key {
                    target,
                    key: "Escape".to_owned(),
                })?;
                let handled = res.get("handled").and_then(Value::as_bool) == Some(true);
                let expect_handled = self.enabled && self.panel_open;
                if handled != expect_handled {
                    return Err(Failure::mismatch("escape-handled", expect_handled, handled));
                }
                if expect_handled {
                    let now = self.harness.now();
                    self.harness
                        .driver_mut()
                        .flush_plugin_events(now, WallTime::EPOCH);
                    self.panel_open = false;
                    self.offset_months = 0;
                }
                Ok(res)
            }
            ClockAction::SetEnabled { enabled } => {
                self.enabled = enabled;
                if !enabled {
                    self.panel_open = false;
                    self.offset_months = 0;
                }
                self.harness.reload_config(&shell_config_json(enabled))?;
                if enabled && let Some(snap) = self.clock.clone() {
                    self.publish_clock(snap)?;
                } else {
                    let now = self.harness.now();
                    self.harness
                        .driver_mut()
                        .flush_plugin_events(now, WallTime::EPOCH);
                }
                self.assert_bar_matches()?;
                Ok(json!({ "enabled": enabled }))
            }
        }
    }
}

struct ClockHost;

impl Host for ClockHost {
    type App = ClockApp;
    type Action = ClockAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<ClockApp, Failure> {
        ClockApp::open()
    }

    fn act(
        &self,
        app: &mut ClockApp,
        action: ClockAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &ClockApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "enabled": app.enabled,
            "panelOpen": app.panel_open,
            "offsetMonths": app.offset_months,
            "hasClock": app.clock.is_some(),
        }))
    }
}

pub struct GaryClockTest;

impl Test for GaryClockTest {
    type State = ();
    type Action = ClockAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-clock".to_owned(),
            description: Some(
                "gary.clock menu bar item and calendar panel: synchronous topic updates, month navigation, jump today, Escape reset, enable/disable"
                    .to_owned(),
            ),
            max_steps: Some(15),
            bug: None,
            services: None,
            hosts: vec!["clock".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("clock", ClockHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<ClockAction>> {
        vec![
            Choice::exact(ClockAction::PublishClock {
                // 2026-11-23 14:49 UTC (Monday)
                unix: 1_795_445_340,
                hour: 14,
                minute: 49,
                utc_offset_secs: 0,
            })
            .weight(3),
            Choice::exact(ClockAction::PublishClock {
                // 2026-12-31 23:30 UTC +02:00 -> 2027-01-01 local
                unix: 1_798_759_800,
                hour: 1,
                minute: 30,
                utc_offset_secs: 7_200,
            })
            .weight(2),
            Choice::exact(ClockAction::PublishClock {
                // 2026-01-01 00:30 UTC -05:00 -> 2025-12-31 local
                unix: 1_767_227_400,
                hour: 19,
                minute: 30,
                utc_offset_secs: -18_000,
            }),
            Choice::exact(ClockAction::PublishClock {
                // 2024-02-29 09:05 UTC (leap day)
                unix: 1_709_197_500,
                hour: 9,
                minute: 5,
                utc_offset_secs: 0,
            }),
            Choice::exact(ClockAction::PublishCalendar {
                mode: CalendarMode::Ungranted,
            }),
            Choice::exact(ClockAction::PublishCalendar {
                mode: CalendarMode::Empty,
            }),
            Choice::exact(ClockAction::PublishCalendar {
                mode: CalendarMode::Populated,
            })
            .weight(2),
            Choice::exact(ClockAction::ClickGrantCalendar),
            Choice::exact(ClockAction::ClickTodayEvent),
            Choice::exact(ClockAction::ClickBar).weight(3),
            Choice::exact(ClockAction::ClickPrevMonth).weight(2),
            Choice::exact(ClockAction::ClickNextMonth).weight(2),
            Choice::exact(ClockAction::ClickToday).weight(2),
            Choice::exact(ClockAction::EscapePanel),
            Choice::exact(ClockAction::SetEnabled { enabled: false }),
            Choice::exact(ClockAction::SetEnabled { enabled: true }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: ClockAction) -> Result<(), Failure> {
        w.send("clock", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<ClockApp>("clock");
        app.harness.check_plugin_invariants(CLOCK_ID, app.enabled)
    }
}
