//! Pure-Rust smart conversions for units, bases, colors, timestamps, timezones, and currency.

mod units;

use crate::fx::{FxRates, normalize_code_bytes};
use crate::math::{MathResult, eval_math_value, format_math_value};
use units::try_unit_conversion;

const MAX_QUERY_LEN: usize = 256;
const MIN_UNIX_SECS: i64 = -62_167_219_200;
const MAX_UNIX_SECS: i64 = 253_402_300_799;

/// Runtime inputs required for clock- and exchange-rate-dependent conversions.
#[derive(Clone, Copy, Debug)]
pub struct ConvertContext<'a> {
    pub now_unix: u64,
    pub utc_offset_secs: i32,
    pub fx: &'a FxRates,
}

/// Evaluates `raw` as a smart conversion, returning `None` when it does not match any format.
#[must_use]
pub fn eval_conversion(raw: &str, ctx: &ConvertContext<'_>) -> Option<MathResult> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_QUERY_LEN {
        return None;
    }
    let (lhs, rhs) = split_to_in(trimmed)?;
    if let Some(res) = try_color_conversion(lhs, rhs) {
        return Some(res);
    }
    if let Some(res) = try_timestamp_conversion(lhs, rhs, ctx) {
        return Some(res);
    }
    if let Some(res) = try_timezone_conversion(lhs, rhs, ctx) {
        return Some(res);
    }
    if let Some(res) = try_base_conversion(lhs, rhs) {
        return Some(res);
    }
    if let Some(res) = try_currency_conversion(lhs, rhs, ctx.fx) {
        return Some(res);
    }
    try_unit_conversion(lhs, rhs)
}

fn split_to_in(input: &str) -> Option<(&str, &str)> {
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut last_sep: Option<(usize, usize)> = None;

    while i < bytes.len() {
        while i < bytes.len() && bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && !bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        let end = i;
        if let Some(tok) = input.get(start..end)
            && (tok.eq_ignore_ascii_case("to") || tok.eq_ignore_ascii_case("in"))
            && start > 0
            && end < bytes.len()
        {
            last_sep = Some((start, end));
        }
    }

    let (start, end) = last_sep?;
    let lhs = input.get(..start)?.trim();
    let rhs = input.get(end..)?.trim();
    if lhs.is_empty() || rhs.is_empty() {
        return None;
    }
    Some((lhs, rhs))
}

fn same_result(value: String) -> MathResult {
    MathResult {
        copy_value: value.clone(),
        display: value,
        swatch_rgb: None,
    }
}

fn eval_amount_expr(expr: &str) -> Option<f64> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return None;
    }
    if is_plain_decimal(trimmed) {
        let value = trimmed.parse::<f64>().ok()?;
        return value.is_finite().then_some(value);
    }
    eval_math_value(trimmed)
}

fn is_plain_decimal(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    if matches!(bytes.get(i), Some(b'+' | b'-')) {
        i += 1;
    }
    let mut saw_digit = false;
    while let Some(&b) = bytes.get(i) {
        if b.is_ascii_digit() {
            saw_digit = true;
            i += 1;
        } else {
            break;
        }
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        while let Some(&b) = bytes.get(i) {
            if b.is_ascii_digit() {
                saw_digit = true;
                i += 1;
            } else {
                break;
            }
        }
    }
    if !saw_digit {
        return false;
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        let mut exp_i = i + 1;
        if matches!(bytes.get(exp_i), Some(b'+' | b'-')) {
            exp_i += 1;
        }
        let exp_start = exp_i;
        while bytes.get(exp_i).is_some_and(u8::is_ascii_digit) {
            exp_i += 1;
        }
        if exp_i == exp_start {
            return false;
        }
        i = exp_i;
    }
    i == bytes.len()
}

fn try_color_conversion(lhs: &str, rhs: &str) -> Option<MathResult> {
    let [r, g, b] = parse_color(lhs)?;
    let out = if rhs.eq_ignore_ascii_case("hex") {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else if rhs.eq_ignore_ascii_case("rgb") {
        format!("rgb({r}, {g}, {b})")
    } else if rhs.eq_ignore_ascii_case("hsl") {
        let (h, s, l) = rgb_to_hsl([r, g, b]);
        format!("hsl({h}, {s}%, {l}%)")
    } else {
        return None;
    };
    Some(MathResult {
        copy_value: out.clone(),
        display: out,
        swatch_rgb: Some([r, g, b]),
    })
}

fn parse_color(input: &str) -> Option<[u8; 3]> {
    let s = input.trim();
    if let Some(hex) = s.strip_prefix('#') {
        return parse_hex_color(hex);
    }
    if let Some(inner) = strip_call_ci(s, "rgb") {
        let mut parts = inner.split(',');
        let r = parse_u8_strict(parts.next()?)?;
        let g = parse_u8_strict(parts.next()?)?;
        let b = parse_u8_strict(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        return Some([r, g, b]);
    }
    if let Some(inner) = strip_call_ci(s, "hsl") {
        let mut parts = inner.split(',');
        let h_raw = parts.next()?.trim().parse::<f64>().ok()?;
        let s_str = parts.next()?.trim();
        let l_str = parts.next()?.trim();
        if parts.next().is_some() || !h_raw.is_finite() {
            return None;
        }
        let s_val = s_str
            .strip_suffix('%')
            .unwrap_or(s_str)
            .trim()
            .parse::<f64>()
            .ok()?;
        let l_val = l_str
            .strip_suffix('%')
            .unwrap_or(l_str)
            .trim()
            .parse::<f64>()
            .ok()?;
        if !s_val.is_finite()
            || !l_val.is_finite()
            || !(0.0..=100.0).contains(&s_val)
            || !(0.0..=100.0).contains(&l_val)
        {
            return None;
        }
        return Some(hsl_to_rgb(h_raw, s_val / 100.0, l_val / 100.0));
    }
    None
}

fn strip_call_ci<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let head = s.get(..name.len())?;
    if !head.eq_ignore_ascii_case(name) {
        return None;
    }
    let rest = s.get(name.len()..)?.trim_start();
    let inner = rest.strip_prefix('(')?.strip_suffix(')')?;
    Some(inner.trim())
}

fn parse_u8_strict(s: &str) -> Option<u8> {
    let t = s.trim();
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse::<u8>().ok()
}

fn parse_hex_color(hex: &str) -> Option<[u8; 3]> {
    let bytes = hex.as_bytes();
    if bytes.len() == 3 {
        let r = hex_nibble(*bytes.first()?)?;
        let g = hex_nibble(*bytes.get(1)?)?;
        let b = hex_nibble(*bytes.get(2)?)?;
        return Some([r * 17, g * 17, b * 17]);
    }
    if bytes.len() == 6 {
        let r = hex_byte(*bytes.first()?, *bytes.get(1)?)?;
        let g = hex_byte(*bytes.get(2)?, *bytes.get(3)?)?;
        let b = hex_byte(*bytes.get(4)?, *bytes.get(5)?)?;
        return Some([r, g, b]);
    }
    None
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn hex_byte(hi: u8, lo: u8) -> Option<u8> {
    Some((hex_nibble(hi)? << 4) | hex_nibble(lo)?)
}

fn rgb_to_hsl([r, g, b]: [u8; 3]) -> (u16, u8, u8) {
    let rf = f64::from(r) / 255.0;
    let gf = f64::from(g) / 255.0;
    let bf = f64::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let l = (max + min) * 0.5;

    let (h, s) = if delta < 1e-12 {
        (0.0, 0.0)
    } else {
        let s = delta / (1.0 - (2.0 * l - 1.0).abs());
        let raw_h = if (max - rf).abs() < 1e-12 {
            ((gf - bf) / delta).rem_euclid(6.0)
        } else if (max - gf).abs() < 1e-12 {
            (bf - rf) / delta + 2.0
        } else {
            (rf - gf) / delta + 4.0
        };
        (raw_h * 60.0, s)
    };

    let h_int = round_to_u16(h.round().rem_euclid(360.0));
    let s_int = round_to_u8((s * 100.0).round().clamp(0.0, 100.0));
    let l_int = round_to_u8((l * 100.0).round().clamp(0.0, 100.0));
    (h_int, s_int, l_int)
}

fn hsl_to_rgb(h_deg: f64, s: f64, l: f64) -> [u8; 3] {
    let h = h_deg.rem_euclid(360.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h / 60.0;
    let x = c * (1.0 - (hp.rem_euclid(2.0) - 1.0).abs());
    let (r1, g1, b1) = if hp < 1.0 {
        (c, x, 0.0)
    } else if hp < 2.0 {
        (x, c, 0.0)
    } else if hp < 3.0 {
        (0.0, c, x)
    } else if hp < 4.0 {
        (0.0, x, c)
    } else if hp < 5.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    let m = l - c * 0.5;
    [
        round_to_u8(((r1 + m) * 255.0).round().clamp(0.0, 255.0)),
        round_to_u8(((g1 + m) * 255.0).round().clamp(0.0, 255.0)),
        round_to_u8(((b1 + m) * 255.0).round().clamp(0.0, 255.0)),
    ]
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "value is clamped to 0..=255 and rounded"
)]
fn round_to_u8(v: f64) -> u8 {
    v.clamp(0.0, 255.0) as u8
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "value is clamped to 0..=360 and rounded"
)]
fn round_to_u16(v: f64) -> u16 {
    v.clamp(0.0, 360.0) as u16
}

fn try_timestamp_conversion(lhs: &str, rhs: &str, ctx: &ConvertContext<'_>) -> Option<MathResult> {
    if lhs.eq_ignore_ascii_case("now") && rhs.eq_ignore_ascii_case("unix") {
        return Some(same_result(ctx.now_unix.to_string()));
    }
    if rhs.eq_ignore_ascii_case("date") {
        let unix_secs = if lhs.eq_ignore_ascii_case("now") {
            i64::try_from(ctx.now_unix).ok()?
        } else {
            parse_signed_decimal_int(lhs)?
        };
        if !(MIN_UNIX_SECS..=MAX_UNIX_SECS).contains(&unix_secs) {
            return None;
        }
        let local_secs = unix_secs.checked_add(i64::from(ctx.utc_offset_secs))?;
        let days = local_secs.div_euclid(86_400);
        let sod = local_secs.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        let hour = sod / 3_600;
        let min = (sod % 3_600) / 60;
        let sec = sod % 60;
        let tz_label = format_utc_offset(ctx.utc_offset_secs);
        return Some(same_result(format!(
            "{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02} {tz_label}"
        )));
    }
    None
}

fn parse_signed_decimal_int(s: &str) -> Option<i64> {
    let t = s.trim();
    let digits = t.strip_prefix('-').unwrap_or(t);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse::<i64>().ok()
}

// Howard Hinnant's civil-from-days algorithm (proleptic Gregorian calendar).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d)
}

fn format_utc_offset(offset_secs: i32) -> String {
    if offset_secs == 0 {
        return "UTC".to_owned();
    }
    let sign = if offset_secs >= 0 { '+' } else { '-' };
    let abs_mins = offset_secs.unsigned_abs() / 60;
    let hh = abs_mins / 60;
    let mm = abs_mins % 60;
    format!("UTC{sign}{hh:02}:{mm:02}")
}

fn try_timezone_conversion(lhs: &str, rhs: &str, ctx: &ConvertContext<'_>) -> Option<MathResult> {
    let (dst_label, dst_offset) = lookup_tz(rhs)?;
    let (utc_mins, src_day_known) = if lhs.eq_ignore_ascii_case("now") {
        let now_secs = i64::try_from(ctx.now_unix).ok()?;
        let tod_mins = now_secs.rem_euclid(86_400) / 60;
        (tod_mins, false)
    } else {
        let (time_str, src_tz_str) = split_last_token(lhs)?;
        let (_, src_offset) = lookup_tz(src_tz_str)?;
        let src_mins = parse_clock_time(time_str)?;
        (src_mins - i64::from(src_offset) / 60, true)
    };
    let dst_total = utc_mins + i64::from(dst_offset) / 60;
    let day_delta = dst_total.div_euclid(1_440);
    let wrapped = dst_total.rem_euclid(1_440);
    let hh = wrapped / 60;
    let mm = wrapped % 60;
    let out = if src_day_known && day_delta != 0 {
        format!("{hh:02}:{mm:02} {dst_label} ({day_delta:+}d)")
    } else {
        format!("{hh:02}:{mm:02} {dst_label}")
    };
    Some(same_result(out))
}

fn split_last_token(s: &str) -> Option<(&str, &str)> {
    let trimmed = s.trim();
    let idx = trimmed.rfind(|c: char| c.is_ascii_whitespace())?;
    let head = trimmed.get(..idx)?.trim();
    let tail = trimmed.get(idx..)?.trim();
    if head.is_empty() || tail.is_empty() {
        None
    } else {
        Some((head, tail))
    }
}

fn parse_clock_time(input: &str) -> Option<i64> {
    let s = input.trim();
    let (core, meridiem) = if s.len() >= 2
        && s.as_bytes()
            .get(s.len() - 2..)
            .is_some_and(|t| t.eq_ignore_ascii_case(b"am"))
    {
        (s.get(..s.len() - 2)?.trim(), Some(false))
    } else if s.len() >= 2
        && s.as_bytes()
            .get(s.len() - 2..)
            .is_some_and(|t| t.eq_ignore_ascii_case(b"pm"))
    {
        (s.get(..s.len() - 2)?.trim(), Some(true))
    } else {
        (s, None)
    };

    let (h, m) = if let Some((hs, ms)) = core.split_once(':') {
        let h = parse_u32_strict(hs)?;
        let m = parse_u32_strict(ms)?;
        if ms.len() != 2 || m > 59 {
            return None;
        }
        (h, m)
    } else if meridiem.is_some() {
        (parse_u32_strict(core)?, 0)
    } else {
        return None;
    };

    let hour24 = match meridiem {
        None => {
            if h > 23 {
                return None;
            }
            h
        }
        Some(is_pm) => {
            if !(1..=12).contains(&h) {
                return None;
            }
            match (h, is_pm) {
                (12, false) => 0,
                (12, true) => 12,
                (v, false) => v,
                (v, true) => v + 12,
            }
        }
    };
    Some(i64::from(hour24) * 60 + i64::from(m))
}

fn parse_u32_strict(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u32>().ok()
}

fn eq_ci_no_spaces(input: &str, target: &str) -> bool {
    let mut ib = input.bytes().filter(|b| !b.is_ascii_whitespace());
    let mut tb = target.bytes();
    loop {
        match (ib.next(), tb.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if a.eq_ignore_ascii_case(&b) => {}
            _ => return false,
        }
    }
}

fn lookup_tz(raw: &str) -> Option<(&'static str, i32)> {
    const TABLE: &[(&str, &str, i32)] = &[
        ("utc", "UTC", 0),
        ("gmt", "GMT", 0),
        ("wet", "WET", 0),
        ("cet", "CET", 3_600),
        ("cest", "CEST", 7_200),
        ("eet", "EET", 7_200),
        ("eest", "EEST", 10_800),
        ("est", "EST", -5 * 3_600),
        ("edt", "EDT", -4 * 3_600),
        ("cst", "CST", -6 * 3_600),
        ("cdt", "CDT", -5 * 3_600),
        ("mst", "MST", -7 * 3_600),
        ("mdt", "MDT", -6 * 3_600),
        ("pst", "PST", -8 * 3_600),
        ("pdt", "PDT", -7 * 3_600),
        ("jst", "JST", 9 * 3_600),
        ("ist", "IST", 5 * 3_600 + 30 * 60),
        ("aest", "AEST", 10 * 3_600),
        ("aedt", "AEDT", 11 * 3_600),
        ("amsterdam", "CET", 3_600),
        ("london", "GMT", 0),
        ("nyc", "EST", -5 * 3_600),
        ("newyork", "EST", -5 * 3_600),
        ("sf", "PST", -8 * 3_600),
        ("sanfrancisco", "PST", -8 * 3_600),
        ("la", "PST", -8 * 3_600),
        ("losangeles", "PST", -8 * 3_600),
        ("chicago", "CST", -6 * 3_600),
        ("tokyo", "JST", 9 * 3_600),
        ("seoul", "KST", 9 * 3_600),
        ("singapore", "SGT", 8 * 3_600),
        ("sydney", "AEST", 10 * 3_600),
        ("berlin", "CET", 3_600),
        ("paris", "CET", 3_600),
        ("dubai", "GST", 4 * 3_600),
    ];
    TABLE
        .iter()
        .find(|(key, _, _)| eq_ci_no_spaces(raw, key))
        .map(|(_, label, offset)| (*label, *offset))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Base {
    Bin,
    Oct,
    Dec,
    Hex,
}

impl Base {
    fn parse(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("bin") || s.eq_ignore_ascii_case("binary") {
            Some(Self::Bin)
        } else if s.eq_ignore_ascii_case("oct") || s.eq_ignore_ascii_case("octal") {
            Some(Self::Oct)
        } else if s.eq_ignore_ascii_case("dec") || s.eq_ignore_ascii_case("decimal") {
            Some(Self::Dec)
        } else if s.eq_ignore_ascii_case("hex") || s.eq_ignore_ascii_case("hexadecimal") {
            Some(Self::Hex)
        } else {
            None
        }
    }

    fn format(self, value: u128, negative: bool) -> String {
        let sign = if negative && value != 0 { "-" } else { "" };
        match self {
            Self::Bin => format!("{sign}0b{value:b}"),
            Self::Oct => format!("{sign}0o{value:o}"),
            Self::Dec => format!("{sign}{value}"),
            Self::Hex => format!("{sign}0x{value:X}"),
        }
    }
}

fn try_base_conversion(lhs: &str, rhs: &str) -> Option<MathResult> {
    let target = Base::parse(rhs)?;
    let (value, negative) = parse_base_int(lhs)?;
    Some(same_result(target.format(value, negative)))
}

fn parse_base_int(input: &str) -> Option<(u128, bool)> {
    let trimmed = input.trim();
    if let Some((digits, base_str)) = split_last_token(trimmed)
        && let Some(base) = Base::parse(base_str)
    {
        let (negative, unsigned) = strip_sign(digits);
        let radix = match base {
            Base::Bin => 2,
            Base::Oct => 8,
            Base::Dec => 10,
            Base::Hex => 16,
        };
        let value = u128::from_str_radix(unsigned, radix).ok()?;
        return Some((value, negative));
    }

    let (negative, unsigned) = strip_sign(trimmed);
    let parsed = if let Some(hex) = unsigned
        .strip_prefix("0x")
        .or_else(|| unsigned.strip_prefix("0X"))
    {
        u128::from_str_radix(hex, 16).ok()
    } else if let Some(bin) = unsigned
        .strip_prefix("0b")
        .or_else(|| unsigned.strip_prefix("0B"))
    {
        u128::from_str_radix(bin, 2).ok()
    } else if let Some(oct) = unsigned
        .strip_prefix("0o")
        .or_else(|| unsigned.strip_prefix("0O"))
    {
        u128::from_str_radix(oct, 8).ok()
    } else if !unsigned.is_empty() && unsigned.bytes().all(|b| b.is_ascii_digit()) {
        unsigned.parse::<u128>().ok()
    } else {
        None
    };
    if let Some(value) = parsed {
        return Some((value, negative));
    }

    let float_val = eval_math_value(trimmed)?;
    if !float_val.is_finite()
        || float_val.fract() != 0.0
        || float_val.abs() > 9_007_199_254_740_992.0
    {
        return None;
    }
    let neg = float_val < 0.0;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "finite integer bounded to exact f64 range"
    )]
    let int_val = float_val.abs() as u128;
    Some((int_val, neg))
}

fn strip_sign(s: &str) -> (bool, &str) {
    if let Some(rest) = s.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = s.strip_prefix('+') {
        (false, rest)
    } else {
        (false, s)
    }
}

fn try_currency_conversion(lhs: &str, rhs: &str, fx: &FxRates) -> Option<MathResult> {
    let dst_bytes = parse_currency_code(rhs, fx)?;
    let dst = std::str::from_utf8(&dst_bytes).ok()?;
    let (amount, src_bytes) = parse_currency_amount(lhs, fx)?;
    let src = std::str::from_utf8(&src_bytes).ok()?;
    let value = fx.convert(amount, src, dst)?;
    let formatted = format_currency_value(value, dst)?;
    Some(MathResult {
        display: format!("{formatted} {dst}"),
        copy_value: formatted,
        swatch_rgb: None,
    })
}

fn currency_symbol(s: &str) -> Option<[u8; 3]> {
    match s {
        "$" => Some(*b"USD"),
        "€" => Some(*b"EUR"),
        "£" => Some(*b"GBP"),
        "¥" => Some(*b"JPY"),
        _ => None,
    }
}

fn parse_currency_code(s: &str, fx: &FxRates) -> Option<[u8; 3]> {
    let t = s.trim();
    if let Some(sym) = currency_symbol(t) {
        let code = std::str::from_utf8(&sym).ok()?;
        return fx.rate_for(code).map(|_| sym);
    }
    let upper = normalize_code_bytes(t)?;
    let code = std::str::from_utf8(&upper).ok()?;
    fx.rate_for(code).map(|_| upper)
}

fn parse_currency_amount(lhs: &str, fx: &FxRates) -> Option<(f64, [u8; 3])> {
    let t = lhs.trim();
    for (sym, code_bytes, code_str) in [
        ("$", *b"USD", "USD"),
        ("€", *b"EUR", "EUR"),
        ("£", *b"GBP", "GBP"),
        ("¥", *b"JPY", "JPY"),
    ] {
        if let Some(rest) = t.strip_prefix(sym).or_else(|| t.strip_suffix(sym)) {
            fx.rate_for(code_str)?;
            let amount = eval_amount_expr(rest)?;
            return Some((amount, code_bytes));
        }
    }
    if let Some((expr, code_str)) = split_last_token(t)
        && let Some(code) = parse_currency_code(code_str, fx)
    {
        return Some((eval_amount_expr(expr)?, code));
    }
    if t.len() > 3 && t.is_ascii() {
        let split = t.len() - 3;
        let suffix = t.get(split..)?;
        if let Some(code) = parse_currency_code(suffix, fx) {
            let expr = t.get(..split)?;
            return Some((eval_amount_expr(expr)?, code));
        }
    }
    None
}

fn format_currency_value(value: f64, code: &str) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let abs = value.abs();
    if abs < 1e-12 {
        return Some("0.00".to_owned());
    }
    if (code == "JPY" || code == "KRW") && abs >= 1.0 {
        let rounded = value.round();
        return Some(format!("{rounded:.0}"));
    }
    if abs < 0.01 || abs >= 1e14 {
        return format_math_value(value);
    }
    let rounded = (value * 100.0).round() / 100.0;
    Some(format!("{rounded:.2}"))
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::units::format_unit_value;
    use super::{ConvertContext, eval_conversion};
    use crate::fx::FxRates;

    fn sample_fx() -> FxRates {
        FxRates::parse_frankfurter_json(
            r#"{"base":"EUR","rates":{"USD":1.10,"GBP":0.85,"JPY":165.0}}"#,
            1_700_000_000,
        )
        .expect("sample fx")
    }

    fn sample_ctx(fx: &FxRates) -> ConvertContext<'_> {
        ConvertContext {
            now_unix: 1_700_000_000,
            utc_offset_secs: 0,
            fx,
        }
    }

    #[tear_pbt::test]
    fn units_and_math_prefix_conversions_match_spec() {
        property(gens::constant(()), |_cx, ()| {
            let fx = sample_fx();
            let ctx = sample_ctx(&fx);

            let r = eval_conversion("0 c to f", &ctx).expect("0c to f");
            prop_assert_eq!(&r.copy_value, "32");
            prop_assert_eq!(&r.display, "32 °F");

            let r = eval_conversion("100 c to f", &ctx).expect("100c to f");
            prop_assert_eq!(&r.copy_value, "212");

            let r = eval_conversion("32°F in °C", &ctx).expect("32f to c");
            prop_assert_eq!(&r.copy_value, "0");

            let r = eval_conversion("0 c to k", &ctx).expect("0c to k");
            prop_assert_eq!(&r.copy_value, "273.15");

            let r = eval_conversion("2 * 5 km to m", &ctx).expect("expr km to m");
            prop_assert_eq!(&r.copy_value, "10000");

            let r = eval_conversion("100cm to m", &ctx).expect("compact unit");
            prop_assert_eq!(&r.copy_value, "1");

            let r = eval_conversion("1 kg to g", &ctx).expect("kg to g");
            prop_assert_eq!(&r.copy_value, "1000");

            let r = eval_conversion("1 gal to l", &ctx).expect("gal to l");
            prop_assert_eq!(&r.copy_value, "3.7854");

            let r = eval_conversion("100 km to mi", &ctx).expect("km to mi");
            prop_assert_eq!(&r.copy_value, "62.1371");
            prop_assert_eq!(&r.display, "62.1371 mi");

            let r = eval_conversion("1 mm to km", &ctx).expect("mm to km");
            prop_assert_eq!(&r.copy_value, "0.000001");
            prop_assert_eq!(&r.display, "0.000001 km");

            prop_assert_eq!(format_unit_value(f64::NAN), None);
            prop_assert_eq!(format_unit_value(f64::INFINITY), None);
            prop_assert_eq!(format_unit_value(-0.0), Some("0".to_owned()));
            prop_assert_eq!(format_unit_value(0.0), Some("0".to_owned()));
            prop_assert_eq!(format_unit_value(1e-4), Some("0.0001".to_owned()));
            prop_assert_eq!(format_unit_value(-1e-4), Some("-0.0001".to_owned()));
            prop_assert_eq!(format_unit_value(1e-6), Some("0.000001".to_owned()));
            prop_assert_eq!(
                format_unit_value(62.137_119_223_733),
                Some("62.1371".to_owned())
            );

            let r = eval_conversion("1 m2 to cm2", &ctx).expect("m2 to cm2");
            prop_assert_eq!(&r.copy_value, "10000");

            let r = eval_conversion("36 km/h to m/s", &ctx).expect("speed");
            prop_assert_eq!(&r.copy_value, "10");

            let r = eval_conversion("2 h to min", &ctx).expect("time");
            prop_assert_eq!(&r.copy_value, "120");

            let r = eval_conversion("1 kib to byte", &ctx).expect("data");
            prop_assert_eq!(&r.copy_value, "1024");

            let r = eval_conversion("16 px to rem", &ctx).expect("css rem");
            prop_assert_eq!(&r.copy_value, "1");

            let r = eval_conversion("16 pt to px", &ctx).expect("css pt disambig");
            prop_assert_eq!(&r.display, "21.3333 px");

            let r = eval_conversion("1 pt to cup", &ctx).expect("vol pt disambig");
            prop_assert_eq!(&r.copy_value, "2");

            let r = eval_conversion("180 deg to rad", &ctx).expect("angle");
            prop_assert_eq!(&r.copy_value, "3.1416");

            prop_assert_eq!(eval_conversion("100 km to kg", &ctx), None);
        })
        .check();
    }

    #[tear_pbt::test]
    fn bases_colors_timestamps_timezones_and_currency_match_spec() {
        property(gens::constant(()), |_cx, ()| {
            let fx = sample_fx();
            let ctx = sample_ctx(&fx);

            prop_assert_eq!(
                eval_conversion("255 to hex", &ctx).map(|r| r.display),
                Some("0xFF".to_owned())
            );
            prop_assert_eq!(
                eval_conversion("0xff to dec", &ctx).map(|r| r.display),
                Some("255".to_owned())
            );
            prop_assert_eq!(
                eval_conversion("42 to bin", &ctx).map(|r| r.display),
                Some("0b101010".to_owned())
            );
            prop_assert_eq!(
                eval_conversion("0o755 to dec", &ctx).map(|r| r.display),
                Some("493".to_owned())
            );

            prop_assert_eq!(
                eval_conversion("#ff5500 to rgb", &ctx).map(|r| r.display),
                Some("rgb(255, 85, 0)".to_owned())
            );
            prop_assert_eq!(
                eval_conversion("#1e1e2e to rgb", &ctx).map(|r| r.display),
                Some("rgb(30, 30, 46)".to_owned())
            );
            prop_assert_eq!(
                eval_conversion("#ff5500 to hsl", &ctx).map(|r| r.display),
                Some("hsl(20, 100%, 50%)".to_owned())
            );
            prop_assert_eq!(
                eval_conversion("rgb(255, 85, 0) to hex", &ctx).map(|r| r.display),
                Some("#ff5500".to_owned())
            );
            prop_assert_eq!(
                eval_conversion("hsl(20, 100%, 50%) to hex", &ctx).map(|r| r.display),
                Some("#ff5500".to_owned())
            );
            prop_assert_eq!(
                eval_conversion("#f50 to rgb", &ctx).map(|r| r.display),
                Some("rgb(255, 85, 0)".to_owned())
            );

            prop_assert_eq!(
                eval_conversion("1700000000 to date", &ctx).map(|r| r.display),
                Some("2023-11-14 22:13:20 UTC".to_owned())
            );
            prop_assert_eq!(
                eval_conversion("now to unix", &ctx).map(|r| r.display),
                Some("1700000000".to_owned())
            );

            prop_assert_eq!(
                eval_conversion("14:00 cet to est", &ctx).map(|r| r.display),
                Some("08:00 EST".to_owned())
            );
            prop_assert_eq!(
                eval_conversion("9am pst in amsterdam", &ctx).map(|r| r.display),
                Some("18:00 CET".to_owned())
            );
            prop_assert_eq!(
                eval_conversion("now in tokyo", &ctx).map(|r| r.display),
                Some("07:13 JST".to_owned())
            );
            prop_assert_eq!(
                eval_conversion("now in nyc", &ctx).map(|r| r.display),
                Some("17:13 EST".to_owned())
            );

            let eur = eval_conversion("110 usd to eur", &ctx).expect("usd to eur");
            prop_assert_eq!(&eur.copy_value, "100.00");
            prop_assert_eq!(&eur.display, "100.00 EUR");

            let sym = eval_conversion("$22 in eur", &ctx).expect("$22 to eur");
            prop_assert_eq!(&sym.display, "20.00 EUR");

            let euro = eval_conversion("€40 to usd", &ctx).expect("€40 to usd");
            prop_assert_eq!(&euro.display, "44.00 USD");

            let gbp_jpy = eval_conversion("85 gbp to jpy", &ctx).expect("gbp to jpy");
            prop_assert_eq!(&gbp_jpy.display, "16500 JPY");

            prop_assert_eq!(eval_conversion("100 usd to zzz", &ctx), None);
        })
        .check();
    }

    #[tear_pbt::test]
    fn hostile_strings_never_panic_or_emit_non_finite() {
        let alphabet = [
            " ", "to", "in", "0", "1", "9", ".", "-", "+", "*", "/", ":", "#", "x", "b", "o", "ff",
            "rgb(", "hsl(", "(", ")", ",", "%", "°", "€", "$", "£", "¥", "c", "f", "k", "km", "pt",
            "px", "usd", "eur", "cet", "nyc", "now", "hex", "date", "unix", "é", "🚀",
        ];
        property(
            gens::vec(gens::constant_from(alphabet), 0..=24),
            |_cx, parts| {
                let fx = sample_fx();
                let ctx = sample_ctx(&fx);
                let query = parts.concat();
                if let Some(res) = eval_conversion(&query, &ctx) {
                    prop_assert!(!res.display.is_empty());
                    prop_assert!(!res.copy_value.is_empty());
                    prop_assert!(!res.display.contains("NaN"));
                    prop_assert!(!res.display.contains("inf"));
                }
            },
        )
        .check();
    }
}
