//! Pure deterministic natural date and duration evaluator (zero ambient clock access).

use super::ConvertContext;
use crate::math::MathResult;

const SECS_PER_DAY: i64 = 86_400;
const DAYS_IN_ERA: i64 = 146_097;
const EPOCH_SHIFT_DAYS: i64 = 719_468;

const MONTH_NAMES: &[(&str, u32)] = &[
    ("jan", 1),
    ("january", 1),
    ("feb", 2),
    ("february", 2),
    ("mar", 3),
    ("march", 3),
    ("apr", 4),
    ("april", 4),
    ("may", 5),
    ("jun", 6),
    ("june", 6),
    ("jul", 7),
    ("july", 7),
    ("aug", 8),
    ("august", 8),
    ("sep", 9),
    ("sept", 9),
    ("september", 9),
    ("oct", 10),
    ("october", 10),
    ("nov", 11),
    ("november", 11),
    ("dec", 12),
    ("december", 12),
];

const WEEKDAY_SHORT: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTH_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CivilDate {
    pub(super) year: i64,
    pub(super) month: u32,
    pub(super) day: u32,
}

/// Evaluates natural date expressions like:
/// - `3 days from now`, `2 weeks ago`, `10 hours from now`, `5 business days from now`
/// - `days until christmas`, `days until new year`, `days until 2027-01-01`
/// - `christmas - today`, `dec 25 - today`, `2027-01-01 - today`
#[must_use]
pub(super) fn try_natural_date(raw: &str, ctx: &ConvertContext<'_>) -> Option<MathResult> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    let local_now = (ctx.now_unix as i64).saturating_add(i64::from(ctx.utc_offset_secs));
    let today_days = local_now.div_euclid(SECS_PER_DAY);
    let today = civil_from_days(today_days);

    if let Some(rest) = lower.strip_suffix(" from now") {
        return eval_relative_offset(rest.trim(), 1, local_now, today_days);
    }
    if let Some(rest) = lower.strip_suffix(" ago") {
        return eval_relative_offset(rest.trim(), -1, local_now, today_days);
    }
    if let Some(target_s) = lower.strip_prefix("days until ") {
        let target = parse_target_date(target_s.trim(), today)?;
        return Some(format_day_diff(days_from_civil(target) - today_days));
    }
    if let Some(target_s) = lower.strip_suffix(" - today") {
        let target = parse_target_date(target_s.trim(), today)?;
        return Some(format_day_diff(days_from_civil(target) - today_days));
    }
    if let Some(target_s) = lower.strip_prefix("today - ") {
        let target = parse_target_date(target_s.trim(), today)?;
        return Some(format_day_diff(today_days - days_from_civil(target)));
    }
    None
}

fn eval_relative_offset(
    spec: &str,
    dir: i64,
    local_now: i64,
    today_days: i64,
) -> Option<MathResult> {
    let parts: Vec<&str> = spec.split_whitespace().collect();
    if parts.len() == 3
        && matches!(parts[1], "business" | "work" | "working")
        && matches!(parts[2], "day" | "days")
    {
        let n = parts[0].parse::<i64>().ok()?;
        if !(0..=10_000).contains(&n) {
            return None;
        }
        let target_days = add_business_days(today_days, n * dir);
        return Some(same_res(format_date(civil_from_days(target_days))));
    }
    if parts.len() != 2 {
        return None;
    }
    let n = parts[0].parse::<i64>().ok()?;
    if !(0..=100_000).contains(&n) {
        return None;
    }
    let unit = parts[1];
    match unit {
        "day" | "days" | "d" => {
            let formatted = format_date(civil_from_days(today_days + n * dir));
            Some(same_res(formatted))
        }
        "week" | "weeks" | "wk" => {
            let formatted = format_date(civil_from_days(today_days + n * 7 * dir));
            Some(same_res(formatted))
        }
        "month" | "months" => {
            let today = civil_from_days(today_days);
            let shifted = add_months(today, n * dir);
            Some(same_res(format_date(shifted)))
        }
        "year" | "years" | "yr" => {
            let today = civil_from_days(today_days);
            let shifted = CivilDate {
                year: today.year + n * dir,
                month: today.month,
                day: today
                    .day
                    .min(days_in_month(today.year + n * dir, today.month)),
            };
            Some(same_res(format_date(shifted)))
        }
        "hour" | "hours" | "h" | "hr" => {
            let target = local_now + n * 3_600 * dir;
            Some(same_res(format_datetime(target)))
        }
        "minute" | "minutes" | "min" => {
            let target = local_now + n * 60 * dir;
            Some(same_res(format_datetime(target)))
        }
        _ => None,
    }
}

fn parse_target_date(spec: &str, today: CivilDate) -> Option<CivilDate> {
    if spec == "today" {
        return Some(today);
    }
    if spec == "tomorrow" {
        return Some(civil_from_days(days_from_civil(today) + 1));
    }
    if spec == "christmas" || spec == "xmas" {
        return Some(next_occurrence(today, 12, 25));
    }
    if spec == "new year" || spec == "new years" || spec == "new year's" {
        return Some(CivilDate {
            year: today.year + 1,
            month: 1,
            day: 1,
        });
    }
    if spec == "halloween" {
        return Some(next_occurrence(today, 10, 31));
    }
    if let Some((y, m, d)) = parse_iso_date(spec) {
        return Some(CivilDate {
            year: y,
            month: m,
            day: d,
        });
    }
    let mut parts = spec.split_whitespace();
    let m_tok = parts.next()?;
    let d_tok = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let month = MONTH_NAMES
        .iter()
        .find(|(name, _)| *name == m_tok)
        .map(|(_, m)| *m)?;
    let day = d_tok.trim_end_matches([',']).parse::<u32>().ok()?;
    if day == 0 || day > 31 {
        return None;
    }
    Some(next_occurrence(today, month, day))
}

fn parse_iso_date(s: &str) -> Option<(i64, u32, u32)> {
    let mut it = s.split('-');
    let y = it.next()?.parse::<i64>().ok()?;
    let m = it.next()?.parse::<u32>().ok()?;
    let d = it.next()?.parse::<u32>().ok()?;
    if it.next().is_some() || !(1..=12).contains(&m) || d == 0 || d > days_in_month(y, m) {
        return None;
    }
    Some((y, m, d))
}

fn next_occurrence(today: CivilDate, month: u32, day: u32) -> CivilDate {
    let this_year = CivilDate {
        year: today.year,
        month,
        day: day.min(days_in_month(today.year, month)),
    };
    if days_from_civil(this_year) >= days_from_civil(today) {
        this_year
    } else {
        let next_y = today.year + 1;
        CivilDate {
            year: next_y,
            month,
            day: day.min(days_in_month(next_y, month)),
        }
    }
}

fn add_business_days(start_days: i64, delta: i64) -> i64 {
    if delta == 0 {
        return start_days;
    }
    let step = if delta > 0 { 1 } else { -1 };
    let mut remaining = delta.abs();
    let mut cur = start_days;
    while remaining > 0 {
        cur += step;
        if weekday_mon0(cur) < 5 {
            remaining -= 1;
        }
    }
    cur
}

fn add_months(date: CivilDate, delta: i64) -> CivilDate {
    let total = date.year * 12 + i64::from(date.month - 1) + delta;
    let year = total.div_euclid(12);
    let month = (total.rem_euclid(12) + 1) as u32;
    let day = date.day.min(days_in_month(year, month));
    CivilDate { year, month, day }
}

fn format_day_diff(diff: i64) -> MathResult {
    let label = match diff {
        0 => "Today (0 days)".to_owned(),
        1 => "1 day".to_owned(),
        -1 => "-1 day".to_owned(),
        n => format!("{n} days"),
    };
    MathResult {
        display: label,
        copy_value: diff.to_string(),
        swatch_rgb: None,
    }
}

fn format_date(d: CivilDate) -> String {
    let wd = WEEKDAY_SHORT[weekday_mon0(days_from_civil(d))];
    let mon = MONTH_SHORT[(d.month.saturating_sub(1) as usize).min(11)];
    format!("{wd}, {mon} {}, {}", d.day, d.year)
}

fn format_datetime(local_unix: i64) -> String {
    let days = local_unix.div_euclid(SECS_PER_DAY);
    let secs = local_unix.rem_euclid(SECS_PER_DAY);
    let hh = secs / 3_600;
    let mm = (secs % 3_600) / 60;
    format!("{} {hh:02}:{mm:02}", format_date(civil_from_days(days)))
}

fn weekday_mon0(days: i64) -> usize {
    (days + 3).rem_euclid(7) as usize
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(y) => 29,
        2 => 28,
        _ => 30,
    }
}

fn days_from_civil(d: CivilDate) -> i64 {
    let y = if d.month <= 2 { d.year - 1 } else { d.year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if d.month > 2 {
        i64::from(d.month) - 3
    } else {
        i64::from(d.month) + 9
    };
    let doy = (153 * mp + 2) / 5 + i64::from(d.day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * DAYS_IN_ERA + doe - EPOCH_SHIFT_DAYS
}

pub(super) fn civil_from_days(days: i64) -> CivilDate {
    let z = days + EPOCH_SHIFT_DAYS;
    let era = z.div_euclid(DAYS_IN_ERA);
    let doe = z - era * DAYS_IN_ERA;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if m <= 2 { y + 1 } else { y };
    CivilDate {
        year,
        month: m,
        day: d,
    }
}

fn same_res(val: String) -> MathResult {
    MathResult {
        copy_value: val.clone(),
        display: val,
        swatch_rgb: None,
    }
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::{ConvertContext, try_natural_date};
    use crate::fx::FxRates;

    #[tear_pbt::test]
    fn natural_date_expressions_are_deterministic() {
        property(gens::constant(()), |_cx, ()| {
            let fx = FxRates::default();
            // 2026-12-22 12:00:00 UTC -> 3 days to Christmas.
            let ctx = ConvertContext {
                now_unix: 1_797_940_800,
                utc_offset_secs: 0,
                fx: &fx,
            };
            prop_assert_eq!(
                try_natural_date("3 days from now", &ctx).map(|r| r.display),
                Some("Fri, Dec 25, 2026".to_owned())
            );
            prop_assert_eq!(
                try_natural_date("days until christmas", &ctx).map(|r| r.display),
                Some("3 days".to_owned())
            );
            prop_assert_eq!(
                try_natural_date("2 weeks ago", &ctx).map(|r| r.display),
                Some("Tue, Dec 8, 2026".to_owned())
            );
            prop_assert_eq!(
                try_natural_date("5 business days from now", &ctx).map(|r| r.display),
                Some("Tue, Dec 29, 2026".to_owned())
            );
        })
        .check();
    }
}
