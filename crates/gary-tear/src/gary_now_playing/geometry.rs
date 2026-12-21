//! Geometry-invariance snapshot helpers for the `gary.now-playing` Tear model.

use gary_types::Rect;
use serde_json::Value;
use tear_host::Failure;

const GEOMETRY_TOL: f32 = 0.01;

#[derive(Clone, Debug)]
pub(super) struct GeometrySnapshot {
    pub(super) mounted_panel: Option<[f32; 4]>,
    pub(super) measured_panel: Option<[f32; 4]>,
    pub(super) panel_elements: Vec<Value>,
    pub(super) bar_elements: Vec<Value>,
    pub(super) bar_pill: Option<[f32; 4]>,
}

pub(super) fn core_rect_to_arr(r: Rect) -> [f32; 4] {
    [
        r.origin.x as f32,
        r.origin.y as f32,
        r.size.width as f32,
        r.size.height as f32,
    ]
}

pub(super) fn parse_rect(el: &Value) -> Result<[f32; 4], Failure> {
    let arr = el
        .get("rect")
        .and_then(Value::as_array)
        .filter(|a| a.len() == 4)
        .ok_or_else(|| Failure::assert("missing-rect", format!("element missing rect: {el}")))?;
    let mut out = [0.0f32; 4];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = arr
            .get(i)
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .ok_or_else(|| Failure::assert("bad-rect", format!("non-numeric rect[{i}]: {el}")))?;
    }
    Ok(out)
}

fn elem_identity(el: &Value) -> String {
    if let Some(k) = el.get("key").and_then(Value::as_str) {
        return format!("key:{k}");
    }
    if let Some(l) = el.get("label").and_then(Value::as_str) {
        return format!("label:{l}");
    }
    let path = el.get("path").and_then(Value::as_str).unwrap_or("");
    let role = el.get("role").and_then(Value::as_str).unwrap_or("");
    format!("{role}@{path}")
}

fn has_excluded_ancestor(elements: &[Value], idx: usize, exclude_slider_children: bool) -> bool {
    let mut cursor = elements[idx].get("parent").and_then(Value::as_u64);
    let mut steps = 0usize;
    while let Some(p_u64) = cursor {
        let p = p_u64 as usize;
        if p >= elements.len() || steps >= elements.len() {
            break;
        }
        if elements[p]
            .get("key")
            .and_then(Value::as_str)
            .is_some_and(|k| {
                k.starts_with("marquee:") || (exclude_slider_children && k.starts_with("slider:"))
            })
        {
            return true;
        }
        cursor = elements[p].get("parent").and_then(Value::as_u64);
        steps += 1;
    }
    false
}

fn fixed_rects(
    elements: &[Value],
    exclude_slider_children: bool,
) -> Result<Vec<(String, [f32; 4])>, Failure> {
    elements
        .iter()
        .enumerate()
        .filter(|(i, _)| !has_excluded_ancestor(elements, *i, exclude_slider_children))
        .map(|(_, el)| Ok((elem_identity(el), parse_rect(el)?)))
        .collect()
}

fn assert_rect_close(
    tag: &'static str,
    label: &str,
    expected: [f32; 4],
    actual: [f32; 4],
) -> Result<(), Failure> {
    if (0..4).all(|i| (expected[i] - actual[i]).abs() <= GEOMETRY_TOL) {
        Ok(())
    } else {
        Err(Failure::assert(
            tag,
            format!("{label} bounced: expected {expected:?}, got {actual:?}"),
        ))
    }
}

fn assert_opt_rect_close(
    tag: &'static str,
    label: &str,
    expected: Option<[f32; 4]>,
    actual: Option<[f32; 4]>,
) -> Result<(), Failure> {
    match (expected, actual) {
        (Some(e), Some(a)) => assert_rect_close(tag, label, e, a),
        (None, None) => Ok(()),
        (e, a) => Err(Failure::mismatch(tag, format!("{e:?}"), format!("{a:?}"))),
    }
}

fn assert_fixed_rects_close(
    tag: &'static str,
    expected: &[(String, [f32; 4])],
    actual: &[(String, [f32; 4])],
) -> Result<(), Failure> {
    if expected.len() != actual.len() {
        return Err(Failure::mismatch(
            tag,
            format!("{} elements", expected.len()),
            format!("{} elements", actual.len()),
        ));
    }
    for ((ek, er), (ak, ar)) in expected.iter().zip(actual.iter()) {
        if ek != ak {
            return Err(Failure::mismatch(tag, ek.clone(), ak.clone()));
        }
        assert_rect_close(tag, ek, *er, *ar)?;
    }
    Ok(())
}

pub(super) fn assert_geometry_unchanged(
    phase: &str,
    before: &GeometrySnapshot,
    after: &GeometrySnapshot,
    exclude_slider_children: bool,
) -> Result<(), Failure> {
    assert_opt_rect_close(
        "mounted-panel-bounce",
        &format!("{phase}: mounted panel"),
        before.mounted_panel,
        after.mounted_panel,
    )?;
    assert_opt_rect_close(
        "measured-panel-bounce",
        &format!("{phase}: measured panel"),
        before.measured_panel,
        after.measured_panel,
    )?;
    assert_opt_rect_close(
        "bar-pill-bounce",
        &format!("{phase}: bar pill"),
        before.bar_pill,
        after.bar_pill,
    )?;
    assert_fixed_rects_close(
        "panel-geometry-bounce",
        &fixed_rects(&before.panel_elements, exclude_slider_children)?,
        &fixed_rects(&after.panel_elements, exclude_slider_children)?,
    )?;
    assert_fixed_rects_close(
        "bar-geometry-bounce",
        &fixed_rects(&before.bar_elements, false)?,
        &fixed_rects(&after.bar_elements, false)?,
    )
}
