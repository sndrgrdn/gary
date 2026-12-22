//! Mixed-unit input conversions and dimensional product/quotient calculations.

use super::units::{Family, UnitDef, convert_family, find_unit, format_unit_value};
use crate::math::MathResult;

fn unit_result(base_val: f64, dst: UnitDef) -> Option<MathResult> {
    let copy_value = format_unit_value(base_val / dst.factor)?;
    Some(MathResult {
        display: format!("{copy_value} {}", dst.label),
        copy_value,
        swatch_rgb: None,
    })
}

/// Handles mixed-unit conversions (`5 ft 3 in to cm`, `1 h 30 min to min`, `2 lb 8 oz to g`).
#[must_use]
pub(super) fn try_mixed_unit_conversion(lhs: &str, rhs: &str) -> Option<MathResult> {
    let dst = find_unit(rhs.trim())?;
    let terms = parse_unit_terms(lhs)?;
    if terms.len() < 2 {
        return None;
    }
    let mut base_sum = 0.0;
    for (val, u) in terms {
        if u.family != dst.family || u.family == Family::Temp {
            return None;
        }
        base_sum += val * u.factor;
    }
    unit_result(base_sum, dst)
}

/// Handles standalone unit arithmetic without `to`/`in`:
/// - Same-family addition/subtraction (`1 h 30 min + 45 min` -> `135 min`)
/// - Dimensional products/quotients (`60 mph * 2 h` -> `120 mi`, `100 km / 2 h` -> `50 km/h`, `12 m * 5 m` -> `60 m²`)
#[must_use]
pub(super) fn try_compound_unit_expr(raw: &str) -> Option<MathResult> {
    let s = raw.trim();
    if let Some((lhs, rhs)) = split_top_op(s, '+') {
        return try_same_family_add(lhs, rhs, 1.0);
    }
    if let Some((lhs, rhs)) = split_top_op(s, '-') {
        return try_same_family_add(lhs, rhs, -1.0);
    }
    if let Some((lhs, rhs)) = split_top_op(s, '*') {
        return try_unit_mul(lhs, rhs);
    }
    if let Some((lhs, rhs)) = split_top_op(s, '/') {
        return try_unit_div(lhs, rhs);
    }
    None
}

fn try_same_family_add(lhs: &str, rhs: &str, sign: f64) -> Option<MathResult> {
    let l_terms = parse_unit_terms(lhs)?;
    let r_terms = parse_unit_terms(rhs)?;
    let target = l_terms.first()?.1;
    if target.family == Family::Temp {
        return None;
    }
    let mut sum = 0.0;
    for (v, u) in &l_terms {
        if u.family != target.family {
            return None;
        }
        sum += v * u.factor;
    }
    for (v, u) in &r_terms {
        if u.family != target.family {
            return None;
        }
        sum += sign * v * u.factor;
    }
    let display_unit = r_terms
        .last()
        .filter(|(_, u)| u.factor <= target.factor)
        .map_or(target, |(_, u)| *u);
    unit_result(sum, display_unit)
}

fn try_unit_mul(lhs: &str, rhs: &str) -> Option<MathResult> {
    let (lv, lu) = parse_single_unit_term(lhs)?;
    let (rv, ru) = parse_single_unit_term(rhs)?;

    // Speed * Time -> Length.
    if let Some(((sv, su), (tv, tu))) = match (lu.family, ru.family) {
        (Family::Speed, Family::Time) => Some(((lv, lu), (rv, ru))),
        (Family::Time, Family::Speed) => Some(((rv, ru), (lv, lu))),
        _ => None,
    } {
        let meters = (sv * su.factor) * (tv * tu.factor);
        let dst = match su.label {
            "mph" => find_unit("mi")?,
            "km/h" => find_unit("km")?,
            "kn" => find_unit("nmi")?,
            _ => find_unit("m")?,
        };
        return unit_result(meters, dst);
    }

    // Length * Length -> Area.
    if lu.family == Family::Length && ru.family == Family::Length {
        let sq_m = (lv * lu.factor) * (rv * ru.factor);
        let dst = match lu.label {
            "ft" => find_unit("ft2")?,
            "in" => find_unit("in2")?,
            "yd" => find_unit("yd2")?,
            "cm" => find_unit("cm2")?,
            "mm" => find_unit("mm2")?,
            "km" => find_unit("km2")?,
            "mi" => find_unit("mi2")?,
            _ => find_unit("m2")?,
        };
        return unit_result(sq_m, dst);
    }

    // Power * Time -> Energy.
    if let Some(((pv, pu), (tv, tu))) = match (lu.family, ru.family) {
        (Family::Power, Family::Time) => Some(((lv, lu), (rv, ru))),
        (Family::Time, Family::Power) => Some(((rv, ru), (lv, lu))),
        _ => None,
    } {
        let joules = (pv * pu.factor) * (tv * tu.factor);
        let dst = if pu.label == "kW" {
            find_unit("kWh")?
        } else {
            find_unit("J")?
        };
        return unit_result(joules, dst);
    }

    None
}

fn try_unit_div(lhs: &str, rhs: &str) -> Option<MathResult> {
    let (lv, lu) = parse_single_unit_term(lhs)?;
    let (rv, ru) = parse_single_unit_term(rhs)?;
    if rv == 0.0 {
        return None;
    }

    // Length / Time -> Speed.
    if lu.family == Family::Length && ru.family == Family::Time {
        let mps = (lv * lu.factor) / (rv * ru.factor);
        let dst = match (lu.label, ru.label) {
            ("mi", "h") => find_unit("mph")?,
            ("km", "h") => find_unit("km/h")?,
            ("nmi", "h") => find_unit("kn")?,
            _ => find_unit("m/s")?,
        };
        return unit_result(mps, dst);
    }

    // Same-family ratio (scalar).
    if lu.family == ru.family && lu.family != Family::Temp {
        let ratio = convert_family(lv, lu, ru) / rv;
        let copy_value = format_unit_value(ratio)?;
        return Some(MathResult {
            display: copy_value.clone(),
            copy_value,
            swatch_rgb: None,
        });
    }

    None
}

fn split_top_op(input: &str, op: char) -> Option<(&str, &str)> {
    let mut found = None;
    for (idx, ch) in input.char_indices() {
        if ch == op && idx > 0 && idx + ch.len_utf8() < input.len() {
            let prev = input[..idx].chars().next_back();
            let next = input[idx + ch.len_utf8()..].chars().next();
            // Avoid splitting inside `km/h` or `m/s` where no whitespace surrounds `/`!
            if op == '/'
                && !prev.is_some_and(char::is_whitespace)
                && !next.is_some_and(char::is_whitespace)
            {
                continue;
            }
            if op == '-' && !prev.is_some_and(char::is_whitespace) {
                continue;
            }
            found = Some((input[..idx].trim(), input[idx + ch.len_utf8()..].trim()));
        }
    }
    let (l, r) = found?;
    if l.is_empty() || r.is_empty() {
        None
    } else {
        Some((l, r))
    }
}

fn parse_single_unit_term(input: &str) -> Option<(f64, UnitDef)> {
    let terms = parse_unit_terms(input)?;
    if terms.len() == 1 {
        Some(terms[0])
    } else {
        None
    }
}

fn parse_unit_terms(input: &str) -> Option<Vec<(f64, UnitDef)>> {
    let tokens: Vec<&str> = input.split_whitespace().collect();
    if tokens.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < tokens.len() {
        let tok = tokens[i];
        if let Ok(val) = tok.parse::<f64>()
            && val.is_finite()
        {
            let unit_tok = tokens.get(i + 1)?;
            let u = find_unit(unit_tok)?;
            out.push((val, u));
            i += 2;
            continue;
        }
        // Attached form like `5ft`, `30min`, `12m`.
        let split_at = tok
            .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
            .filter(|&p| p > 0)?;
        let (num_s, unit_s) = tok.split_at(split_at);
        let val = num_s.parse::<f64>().ok()?;
        if !val.is_finite() {
            return None;
        }
        let u = find_unit(unit_s)?;
        out.push((val, u));
        i += 1;
    }
    if out.is_empty() { None } else { Some(out) }
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::{try_compound_unit_expr, try_mixed_unit_conversion};

    #[tear_pbt::test]
    fn mixed_and_compound_units_evaluate_correctly() {
        property(gens::constant(()), |_cx, ()| {
            prop_assert_eq!(
                try_mixed_unit_conversion("5 ft 3 in", "cm").map(|r| r.display),
                Some("160.02 cm".to_owned())
            );
            prop_assert_eq!(
                try_mixed_unit_conversion("1 h 30 min", "min").map(|r| r.display),
                Some("90 min".to_owned())
            );
            prop_assert_eq!(
                try_compound_unit_expr("1 h 30 min + 45 min").map(|r| r.display),
                Some("135 min".to_owned())
            );
            prop_assert_eq!(
                try_compound_unit_expr("60 mph * 2 h").map(|r| r.display),
                Some("120 mi".to_owned())
            );
            prop_assert_eq!(
                try_compound_unit_expr("100 km / 2 h").map(|r| r.display),
                Some("50 km/h".to_owned())
            );
            prop_assert_eq!(
                try_compound_unit_expr("12 m * 5 m").map(|r| r.display),
                Some("60 m²".to_owned())
            );
        })
        .check();
    }
}
