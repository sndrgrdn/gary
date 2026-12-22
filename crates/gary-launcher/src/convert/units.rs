//! Unit family conversion table and affine temperature conversion.

use std::f64::consts::{PI, TAU};

use super::{eval_amount_expr, split_last_token};
use crate::math::{MathResult, format_math_value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Family {
    Length,
    Mass,
    Temp,
    Volume,
    Area,
    Speed,
    Time,
    Data,
    Energy,
    Power,
    Pressure,
    Frequency,
    Css,
    Angle,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct UnitDef {
    pub(super) alias: &'static str,
    pub(super) family: Family,
    pub(super) label: &'static str,
    pub(super) factor: f64,
}

const fn unit(alias: &'static str, family: Family, label: &'static str, factor: f64) -> UnitDef {
    UnitDef {
        alias,
        family,
        label,
        factor,
    }
}

const UNITS: &[UnitDef] = &[
    // Length (base: m)
    unit("mm", Family::Length, "mm", 0.001),
    unit("cm", Family::Length, "cm", 0.01),
    unit("m", Family::Length, "m", 1.0),
    unit("km", Family::Length, "km", 1_000.0),
    unit("in", Family::Length, "in", 0.0254),
    unit("ft", Family::Length, "ft", 0.3048),
    unit("yd", Family::Length, "yd", 0.9144),
    unit("mi", Family::Length, "mi", 1_609.344),
    unit("nmi", Family::Length, "nmi", 1_852.0),
    // Mass (base: kg)
    unit("mg", Family::Mass, "mg", 1e-6),
    unit("g", Family::Mass, "g", 0.001),
    unit("kg", Family::Mass, "kg", 1.0),
    unit("t", Family::Mass, "t", 1_000.0),
    unit("oz", Family::Mass, "oz", 0.028_349_523_125),
    unit("lb", Family::Mass, "lb", 0.453_592_37),
    unit("lbs", Family::Mass, "lb", 0.453_592_37),
    unit("st", Family::Mass, "st", 6.350_293_18),
    // Temperature (affine, factor unused)
    unit("c", Family::Temp, "°C", 0.0),
    unit("°c", Family::Temp, "°C", 0.0),
    unit("celsius", Family::Temp, "°C", 0.0),
    unit("f", Family::Temp, "°F", 1.0),
    unit("°f", Family::Temp, "°F", 1.0),
    unit("fahrenheit", Family::Temp, "°F", 1.0),
    unit("k", Family::Temp, "K", 2.0),
    unit("kelvin", Family::Temp, "K", 2.0),
    // Volume (base: l, US customary)
    unit("ml", Family::Volume, "ml", 0.001),
    unit("cl", Family::Volume, "cl", 0.01),
    unit("dl", Family::Volume, "dl", 0.1),
    unit("l", Family::Volume, "l", 1.0),
    unit("tsp", Family::Volume, "tsp", 0.004_928_921_593_75),
    unit("tbsp", Family::Volume, "tbsp", 0.014_786_764_781_25),
    unit("floz", Family::Volume, "fl oz", 0.029_573_529_562_5),
    unit("cup", Family::Volume, "cup", 0.236_588_236_5),
    unit("pt", Family::Volume, "pt", 0.473_176_473),
    unit("qt", Family::Volume, "qt", 0.946_352_946),
    unit("gal", Family::Volume, "gal", 3.785_411_784),
    // Area (base: m²)
    unit("mm2", Family::Area, "mm²", 1e-6),
    unit("mm²", Family::Area, "mm²", 1e-6),
    unit("cm2", Family::Area, "cm²", 1e-4),
    unit("cm²", Family::Area, "cm²", 1e-4),
    unit("m2", Family::Area, "m²", 1.0),
    unit("m²", Family::Area, "m²", 1.0),
    unit("km2", Family::Area, "km²", 1e6),
    unit("km²", Family::Area, "km²", 1e6),
    unit("ha", Family::Area, "ha", 1e4),
    unit("in2", Family::Area, "in²", 0.000_645_16),
    unit("in²", Family::Area, "in²", 0.000_645_16),
    unit("ft2", Family::Area, "ft²", 0.092_903_04),
    unit("ft²", Family::Area, "ft²", 0.092_903_04),
    unit("sqft", Family::Area, "ft²", 0.092_903_04),
    unit("yd2", Family::Area, "yd²", 0.836_127_36),
    unit("yd²", Family::Area, "yd²", 0.836_127_36),
    unit("acre", Family::Area, "acre", 4_046.856_422_4),
    unit("mi2", Family::Area, "mi²", 2_589_988.110_336),
    unit("mi²", Family::Area, "mi²", 2_589_988.110_336),
    // Speed (base: m/s)
    unit("m/s", Family::Speed, "m/s", 1.0),
    unit("mps", Family::Speed, "m/s", 1.0),
    unit("km/h", Family::Speed, "km/h", 1.0 / 3.6),
    unit("kph", Family::Speed, "km/h", 1.0 / 3.6),
    unit("kmh", Family::Speed, "km/h", 1.0 / 3.6),
    unit("mph", Family::Speed, "mph", 0.447_04),
    unit("kn", Family::Speed, "kn", 1_852.0 / 3_600.0),
    unit("kt", Family::Speed, "kn", 1_852.0 / 3_600.0),
    unit("knots", Family::Speed, "kn", 1_852.0 / 3_600.0),
    // Time (base: s)
    unit("ns", Family::Time, "ns", 1e-9),
    unit("us", Family::Time, "µs", 1e-6),
    unit("µs", Family::Time, "µs", 1e-6),
    unit("ms", Family::Time, "ms", 1e-3),
    unit("s", Family::Time, "s", 1.0),
    unit("sec", Family::Time, "s", 1.0),
    unit("min", Family::Time, "min", 60.0),
    unit("h", Family::Time, "h", 3_600.0),
    unit("hr", Family::Time, "h", 3_600.0),
    unit("hour", Family::Time, "h", 3_600.0),
    unit("hours", Family::Time, "h", 3_600.0),
    unit("mins", Family::Time, "min", 60.0),
    unit("minute", Family::Time, "min", 60.0),
    unit("minutes", Family::Time, "min", 60.0),
    unit("secs", Family::Time, "s", 1.0),
    unit("second", Family::Time, "s", 1.0),
    unit("seconds", Family::Time, "s", 1.0),
    unit("d", Family::Time, "d", 86_400.0),
    unit("day", Family::Time, "d", 86_400.0),
    unit("days", Family::Time, "d", 86_400.0),
    unit("workday", Family::Time, "work days", 28_800.0),
    unit("workdays", Family::Time, "work days", 28_800.0),
    unit("work day", Family::Time, "work days", 28_800.0),
    unit("work days", Family::Time, "work days", 28_800.0),
    unit("workweek", Family::Time, "work weeks", 144_000.0),
    unit("workweeks", Family::Time, "work weeks", 144_000.0),
    unit("work week", Family::Time, "work weeks", 144_000.0),
    unit("work weeks", Family::Time, "work weeks", 144_000.0),
    unit("wk", Family::Time, "wk", 604_800.0),
    unit("week", Family::Time, "wk", 604_800.0),
    unit("weeks", Family::Time, "wk", 604_800.0),
    unit("yr", Family::Time, "yr", 31_557_600.0),
    unit("year", Family::Time, "yr", 31_557_600.0),
    unit("years", Family::Time, "yr", 31_557_600.0),
    // Extra length/mass aliases
    unit("meter", Family::Length, "m", 1.0),
    unit("meters", Family::Length, "m", 1.0),
    unit("kilometer", Family::Length, "km", 1_000.0),
    unit("kilometers", Family::Length, "km", 1_000.0),
    unit("mile", Family::Length, "mi", 1_609.344),
    unit("miles", Family::Length, "mi", 1_609.344),
    unit("foot", Family::Length, "ft", 0.3048),
    unit("feet", Family::Length, "ft", 0.3048),
    unit("inch", Family::Length, "in", 0.0254),
    unit("inches", Family::Length, "in", 0.0254),
    unit("yard", Family::Length, "yd", 0.9144),
    unit("yards", Family::Length, "yd", 0.9144),
    unit("gram", Family::Mass, "g", 0.001),
    unit("grams", Family::Mass, "g", 0.001),
    unit("kilogram", Family::Mass, "kg", 1.0),
    unit("kilograms", Family::Mass, "kg", 1.0),
    unit("pound", Family::Mass, "lb", 0.453_592_37),
    unit("pounds", Family::Mass, "lb", 0.453_592_37),
    unit("ounce", Family::Mass, "oz", 0.028_349_523_125),
    unit("ounces", Family::Mass, "oz", 0.028_349_523_125),
    // Energy (base: J)
    unit("j", Family::Energy, "J", 1.0),
    unit("kj", Family::Energy, "kJ", 1_000.0),
    unit("mj", Family::Energy, "MJ", 1_000_000.0),
    unit("cal", Family::Energy, "cal", 4.184),
    unit("kcal", Family::Energy, "kcal", 4_184.0),
    unit("wh", Family::Energy, "Wh", 3_600.0),
    unit("kwh", Family::Energy, "kWh", 3_600_000.0),
    unit("btu", Family::Energy, "BTU", 1_055.055_85),
    // Power (base: W)
    unit("w", Family::Power, "W", 1.0),
    unit("kw", Family::Power, "kW", 1_000.0),
    unit("mw", Family::Power, "MW", 1_000_000.0),
    unit("hp", Family::Power, "hp", 745.699_872),
    // Pressure (base: Pa)
    unit("pa", Family::Pressure, "Pa", 1.0),
    unit("hpa", Family::Pressure, "hPa", 100.0),
    unit("kpa", Family::Pressure, "kPa", 1_000.0),
    unit("bar", Family::Pressure, "bar", 100_000.0),
    unit("psi", Family::Pressure, "psi", 6_894.757_29),
    unit("atm", Family::Pressure, "atm", 101_325.0),
    // Frequency (base: Hz)
    unit("hz", Family::Frequency, "Hz", 1.0),
    unit("khz", Family::Frequency, "kHz", 1_000.0),
    unit("mhz", Family::Frequency, "MHz", 1_000_000.0),
    unit("ghz", Family::Frequency, "GHz", 1_000_000_000.0),
    // Data (base: bit)
    unit("b", Family::Data, "bit", 1.0),
    unit("bit", Family::Data, "bit", 1.0),
    unit("byte", Family::Data, "B", 8.0),
    unit("bytes", Family::Data, "B", 8.0),
    unit("kb", Family::Data, "KB", 8_000.0),
    unit("mb", Family::Data, "MB", 8_000_000.0),
    unit("gb", Family::Data, "GB", 8_000_000_000.0),
    unit("tb", Family::Data, "TB", 8_000_000_000_000.0),
    unit("pb", Family::Data, "PB", 8_000_000_000_000_000.0),
    unit("kib", Family::Data, "KiB", 8_192.0),
    unit("mib", Family::Data, "MiB", 8_388_608.0),
    unit("gib", Family::Data, "GiB", 8_589_934_592.0),
    unit("tib", Family::Data, "TiB", 8_796_093_022_208.0),
    // CSS (base: px, 16px root)
    unit("px", Family::Css, "px", 1.0),
    unit("rem", Family::Css, "rem", 16.0),
    unit("em", Family::Css, "em", 16.0),
    unit("pt", Family::Css, "pt", 96.0 / 72.0),
    unit("pc", Family::Css, "pc", 16.0),
    // Angles (base: rad)
    unit("deg", Family::Angle, "deg", PI / 180.0),
    unit("rad", Family::Angle, "rad", 1.0),
    unit("grad", Family::Angle, "grad", PI / 200.0),
    unit("turn", Family::Angle, "turn", TAU),
];

pub(super) fn find_unit(name: &str) -> Option<UnitDef> {
    let key = name.trim();
    UNITS
        .iter()
        .find(|u| u.alias.eq_ignore_ascii_case(key))
        .copied()
}

pub(super) fn convert_family(value: f64, src: UnitDef, dst: UnitDef) -> f64 {
    if src.family == Family::Temp {
        convert_temp(value, src.label, dst.label)
    } else {
        (value * src.factor) / dst.factor
    }
}

pub(super) fn try_unit_conversion(lhs: &str, rhs: &str) -> Option<MathResult> {
    let dst_key = rhs.trim();
    let (expr, src_raw) = split_amount_and_unit(lhs)?;
    let src_key = src_raw.trim();
    let amount = eval_amount_expr(expr)?;

    let (src, dst) = UNITS
        .iter()
        .filter(|u| u.alias.eq_ignore_ascii_case(src_key))
        .find_map(|src| {
            UNITS
                .iter()
                .find(|dst| dst.family == src.family && dst.alias.eq_ignore_ascii_case(dst_key))
                .map(|dst| (*src, *dst))
        })?;
    let out = if src.family == Family::Temp {
        convert_temp(amount, src.label, dst.label)
    } else {
        (amount * src.factor) / dst.factor
    };
    let copy_value = format_unit_value(out)?;
    Some(MathResult {
        display: format!("{copy_value} {}", dst.label),
        copy_value,
        swatch_rgb: None,
    })
}

pub(super) fn format_unit_value(value: f64) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    if value == 0.0 {
        return Some("0".to_owned());
    }
    let abs = value.abs();
    if abs < 1e-4 || abs >= 1e16 {
        return format_math_value(value);
    }
    let rounded = (value * 10_000.0).round() / 10_000.0;
    let raw = format!("{rounded:.4}");
    let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        Some("0".to_owned())
    } else {
        Some(trimmed.to_owned())
    }
}

fn split_amount_and_unit(lhs: &str) -> Option<(&str, &str)> {
    let trimmed = lhs.trim();
    if let Some((expr, unit_str)) = split_last_token(trimmed)
        && UNITS.iter().any(|u| u.alias.eq_ignore_ascii_case(unit_str))
    {
        return Some((expr, unit_str));
    }
    let mut best: Option<usize> = None;
    for u in UNITS {
        if trimmed.len() <= u.alias.len() {
            continue;
        }
        let Some(cut) = trimmed.len().checked_sub(u.alias.len()) else {
            continue;
        };
        if trimmed.is_char_boundary(cut)
            && trimmed
                .get(cut..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(u.alias))
        {
            best = Some(best.map_or(cut, |prev| prev.min(cut)));
        }
    }
    let cut = best?;
    let expr = trimmed.get(..cut)?.trim();
    let unit_str = trimmed.get(cut..)?.trim();
    if expr.is_empty() || unit_str.is_empty() {
        None
    } else {
        Some((expr, unit_str))
    }
}

fn convert_temp(value: f64, from_label: &str, to_label: &str) -> f64 {
    if from_label == to_label {
        return value;
    }
    match (from_label, to_label) {
        ("°C", "°F") => value * 9.0 / 5.0 + 32.0,
        ("°F", "°C") => (value - 32.0) * 5.0 / 9.0,
        ("°C", "K") => value + 273.15,
        ("K", "°C") => value - 273.15,
        ("°F", "K") => (value - 32.0) * 5.0 / 9.0 + 273.15,
        ("K", "°F") => (value - 273.15) * 9.0 / 5.0 + 32.0,
        _ => value,
    }
}
