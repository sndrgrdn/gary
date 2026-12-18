#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::time::Duration;

use gary_types::{
    CapabilityName, ColorError, ColorExpr, DisplayId, DisplayInfo, Hotkey, Instant, KeyName,
    MediaKey, Modifiers, Permission, PluginId, PluginKind, Point, Rect, RestartBudget,
    RestartOutcome, Rgba, ScreenSelector, Size, SurfaceAddress, SurfaceName, Topic,
    TopicCapability, WallTime, generators,
};
use hegel::{TestCase, generators as gs};

#[hegel::test]
fn plugin_id_display_roundtrips(tc: TestCase) {
    let id = tc.draw(generators::plugin_ids());
    let reparsed = PluginId::parse(&id.to_string());
    assert_eq!(reparsed, Ok(id));
}

#[hegel::test]
fn plugin_id_rejects_single_segment_and_uppercase(tc: TestCase) {
    let raw = tc.draw(gs::text().min_size(0).max_size(40));
    let valid_expected = raw.len() <= PluginId::MAX_LEN
        && raw.split('.').count() >= 2
        && raw.split('.').all(|seg| {
            let b = seg.as_bytes();
            !b.is_empty()
                && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
                && b.iter()
                    .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        });
    assert_eq!(PluginId::parse(&raw).is_ok(), valid_expected);
}

#[hegel::test]
fn surface_address_display_and_json_roundtrip(tc: TestCase) {
    let addr = tc.draw(generators::surface_addresses());
    let text = addr.to_string();
    assert_eq!(SurfaceAddress::parse(&text), Ok(addr.clone()));
    let json = serde_json::to_string(&addr).expect("serialize");
    let from_json: SurfaceAddress = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(from_json, addr);
    if addr.surface.is_main() {
        assert!(!text.contains(':'));
    } else {
        assert!(text.contains(':'));
    }
}

#[hegel::test]
fn surface_address_rejects_extra_colons_and_empty_parts(tc: TestCase) {
    let a = tc.draw(generators::plugin_ids());
    let s = tc.draw(generators::surface_names());
    assert!(SurfaceAddress::parse(&format!("{a}:{s}:extra")).is_err());
    assert!(SurfaceAddress::parse(&format!(":{s}")).is_err());
    assert!(SurfaceAddress::parse(&format!("{a}:")).is_err());
}

#[hegel::test]
fn plugin_kind_roundtrips(tc: TestCase) {
    let kind = tc.draw(generators::plugin_kinds());
    assert_eq!(PluginKind::parse(kind.as_str()), Ok(kind));
    assert_eq!(
        kind.hides_on_unhandled_key("escape"),
        matches!(kind, PluginKind::Menu | PluginKind::Overlay)
    );
}

#[hegel::test]
fn capability_and_permission_roundtrip(tc: TestCase) {
    let cap = tc.draw(generators::capability_names());
    assert_eq!(CapabilityName::parse(cap.as_str()), Ok(cap));
    assert_eq!(TopicCapability::new(cap).is_ok(), cap.has_topic());
    let perm = tc.draw(generators::permissions());
    assert_eq!(Permission::parse(perm.as_str()), Ok(perm));
}

#[hegel::test]
fn topic_roundtrips_display_and_json(tc: TestCase) {
    let topic = tc.draw(generators::topics());
    assert_eq!(Topic::parse(&topic.to_string()), Ok(topic.clone()));
    let json = serde_json::to_string(&topic).expect("serialize");
    let from_json: Topic = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(from_json, topic);
}

#[hegel::test]
fn hotkey_and_media_key_roundtrip(tc: TestCase) {
    let hk = tc.draw(generators::hotkeys());
    assert_eq!(Hotkey::parse(&hk.to_string()), Ok(hk));
    let json = serde_json::to_string(&hk).expect("serialize");
    let from_json: Hotkey = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(from_json, hk);

    let mk = tc.draw(generators::media_keys());
    assert_eq!(MediaKey::parse(mk.as_str()), Ok(mk));
}

#[hegel::test]
fn hotkey_rejects_duplicate_modifiers_missing_modifiers_and_whitespace(tc: TestCase) {
    let key = tc.draw(gs::sampled_from(&["a", "space", "return", "f1"][..]));
    assert!(Hotkey::parse(key).is_err());
    assert!(Hotkey::parse(&format!("cmd+cmd+{key}")).is_err());
    assert!(Hotkey::parse(&format!("ctrl + {key}")).is_err());
    assert!(Hotkey::new(Modifiers::NONE, KeyName::parse(key).expect("key")).is_none());
}

#[hegel::test]
fn rgba_hex_and_serde_clamping(tc: TestCase) {
    let color = tc.draw(generators::rgba_colors());
    let hex = color.to_hex();
    let parsed = Rgba::parse_hex(&hex).expect("hex from to_hex must parse");
    assert!((parsed.r() - color.r()).abs() < 1e-9);
    assert!((parsed.g() - color.g()).abs() < 1e-9);
    assert!((parsed.b() - color.b()).abs() < 1e-9);
    assert!((parsed.a() - color.a()).abs() < 1e-9);

    let r = tc.draw(gs::floats::<f64>().allow_nan(false).allow_infinity(false));
    let g = tc.draw(gs::floats::<f64>().allow_nan(false).allow_infinity(false));
    let b = tc.draw(gs::floats::<f64>().allow_nan(false).allow_infinity(false));
    let a = tc.draw(gs::floats::<f64>().allow_nan(false).allow_infinity(false));
    let raw = serde_json::json!({ "r": r, "g": g, "b": b, "a": a }).to_string();
    let de: Rgba = serde_json::from_str(&raw).expect("finite floats clamp");
    assert!((0.0..=1.0).contains(&de.r()));
    assert!((0.0..=1.0).contains(&de.g()));
    assert!((0.0..=1.0).contains(&de.b()));
    assert!((0.0..=1.0).contains(&de.a()));
    assert!((0.0..=1.0).contains(&de.relative_luminance()));
}

#[hegel::test]
fn contrast_ratio_symmetric_and_bounded(tc: TestCase) {
    let a = tc.draw(generators::rgba_colors());
    let b = tc.draw(generators::rgba_colors());
    let ab = a.contrast_ratio(b);
    let ba = b.contrast_ratio(a);
    assert!((ab - ba).abs() < 1e-12);
    assert!((1.0..=21.0001).contains(&ab));
}

#[hegel::test]
fn ensure_contrast_reaches_aaa_and_handles_nan_target(tc: TestCase) {
    let fg = tc.draw(generators::rgba_colors());
    let bg = tc.draw(generators::rgba_colors()).with_alpha(1.0);
    assert_eq!(fg.ensure_contrast(bg, f64::NAN), fg);
    assert_eq!(fg.ensure_contrast(bg, 0.5), fg);
    let target = 7.0;
    let adjusted = fg.ensure_contrast(bg, target);
    let best_possible = Rgba::WHITE
        .contrast_ratio(bg)
        .max(Rgba::BLACK.contrast_ratio(bg));
    if best_possible >= target {
        assert!(
            adjusted.contrast_ratio(bg) + 1e-4 >= target,
            "adjusted contrast {} < target {} (best {})",
            adjusted.contrast_ratio(bg),
            target,
            best_possible
        );
    }
    assert!((adjusted.a() - fg.a()).abs() < 1e-12);
}

#[hegel::test]
fn color_expr_respects_max_depth(tc: TestCase) {
    let depth = tc.draw(gs::integers::<usize>().min_value(0).max_value(24));
    let mut expr = String::from("#112233");
    for _ in 0..depth {
        expr = format!("lighten({expr}, 0.1)");
    }
    let parsed = ColorExpr::parse(&expr);
    if depth <= ColorExpr::MAX_DEPTH {
        let mut tokens = BTreeMap::new();
        tokens.insert("accent".to_owned(), Rgba::WHITE);
        assert!(parsed.and_then(|e| e.evaluate(&tokens)).is_ok());
    } else {
        assert_eq!(parsed, Err(ColorError::MaxDepthExceeded));
    }
}

#[hegel::test]
fn wall_time_saturating_add_matches_i128_oracle(tc: TestCase) {
    let base = tc.draw(gs::integers::<i64>());
    let secs = tc.draw(gs::integers::<u64>());
    let nanos = tc.draw(gs::integers::<u32>().max_value(999_999_999));
    let dur = Duration::new(secs, nanos);
    let got = WallTime::from_micros(base).saturating_add(dur).as_micros();
    let expected = (i128::from(base) + (i128::from(secs) * 1_000_000 + i128::from(nanos / 1000)))
        .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
    assert_eq!(got, expected);
}

#[hegel::test]
fn screen_selector_main_agrees_with_index_zero_across_permutations(tc: TestCase) {
    let d0 = tc.draw(generators::display_infos(0));
    let d1 = tc.draw(generators::display_infos(1));
    let d2 = tc.draw(generators::display_infos(2));
    let perm = if tc.draw(gs::booleans()) {
        vec![d2, d1, d0]
    } else {
        vec![d1, d0, d2]
    };
    let main = ScreenSelector::Main.select(&perm, None);
    let idx0 = ScreenSelector::Index(0).select(&perm, None);
    assert_eq!(main, idx0);
    assert_eq!(main.len(), 1);
    assert!(main[0].is_main());
}

#[hegel::test]
fn display_attachment_ignores_off_display_and_nan_and_is_idempotent(tc: TestCase) {
    let display = tc.draw(generators::display_infos(0));
    let nan_rect = Rect::new(f64::NAN, 0.0, 10.0, 10.0);
    assert!(display.attachment(nan_rect).origin.x.is_nan());

    let off_right = Rect::new(
        display.frame.max_x() + 50.0,
        display.frame.max_y() - 5.0,
        20.0,
        10.0,
    );
    assert_eq!(display.attachment(off_right), off_right);

    let above = Rect::new(10.0, display.frame.max_y() + 10.0, 20.0, 10.0);
    assert_eq!(display.attachment(above), above);

    let inside_band = Rect::new(20.0, display.frame.max_y() - display.band + 1.0, 40.0, 12.0);
    let snapped = display.attachment(inside_band);
    assert_eq!(snapped.size.height, display.band);
    assert_eq!(display.attachment(snapped), snapped);
}

#[hegel::test]
fn restart_budget_holds_invariants_under_arbitrary_monotonic_and_backwards_timestamps(
    tc: TestCase,
) {
    let mut budget = tc.draw(generators::restart_budgets());
    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(30));
    for _ in 0..steps {
        let op = tc.draw(gs::integers::<u8>().min_value(0).max_value(4));
        let ts = tc.draw(generators::instants());
        match op {
            0..=2 => {
                let out = budget.record(ts);
                match out {
                    RestartOutcome::Allow { failures_in_window } => {
                        assert!(failures_in_window < budget.limit());
                    }
                    RestartOutcome::Exhausted { failures_in_window } => {
                        assert_eq!(failures_in_window, budget.limit());
                    }
                }
            }
            3 => {
                let c = budget.count_at(ts);
                assert!(c <= budget.limit());
            }
            _ => budget.reset(),
        }
        budget
            .check_invariants()
            .expect("invariants must always hold");
    }
}

#[test]
fn budget_future_timestamps_and_display_id_and_rect_validation() {
    let mut b = RestartBudget::new(NonZeroUsize::MIN.saturating_add(2), Duration::from_secs(10));
    assert_eq!(
        b.record(Instant::from_millis(50_000)),
        RestartOutcome::Allow {
            failures_in_window: 1
        }
    );
    assert_eq!(b.count_at(Instant::from_millis(10_000)), 0);
    assert_eq!(b.count_at(Instant::from_millis(50_000)), 1);
    assert_eq!(b.count_at(Instant::from_millis(60_000)), 1);
    assert_eq!(b.count_at(Instant::from_millis(60_001)), 0);

    assert!(DisplayId::parse("   ").is_err());
    assert!(DisplayId::parse("a\0b").is_err());
    assert!(DisplayId::parse("main-1").is_ok());

    let neg = Rect::new(0.0, 0.0, -5.0, 10.0);
    assert!(!neg.contains(Point::ZERO));
    assert!(SurfaceName::parse("").is_err());
    let _d = DisplayInfo {
        id: DisplayId::parse("d0").unwrap(),
        index: 0,
        frame: Rect::new(0.0, 0.0, 1440.0, 900.0),
        band: 32.0,
        notch: None,
        refresh_rate: 120,
    };
    assert_eq!(Size::ZERO.width, 0.0);
}

#[hegel::test]
fn rect_valid_guarantees_finite_max_bounds_and_contains_origin(tc: hegel::TestCase) {
    let x = tc.draw(hegel::generators::floats::<f64>());
    let y = tc.draw(hegel::generators::floats::<f64>());
    let w = tc.draw(hegel::generators::floats::<f64>());
    let h = tc.draw(hegel::generators::floats::<f64>());
    let r = gary_types::Rect::new(x, y, w, h);
    if r.is_valid() {
        assert!(
            r.max_x().is_finite(),
            "valid rect must have finite max_x: {r:?}"
        );
        assert!(
            r.max_y().is_finite(),
            "valid rect must have finite max_y: {r:?}"
        );
        assert!(
            r.contains(r.origin),
            "valid rect must contain its origin: {r:?}"
        );
    }
    // Explicit regression pin for the 1e308 overflow counterexample.
    assert!(!gary_types::Rect::new(1e308, 0.0, 1e308, 10.0).is_valid());
    assert!(!gary_types::Rect::new(0.0, 1e308, 10.0, 1e308).is_valid());
}
