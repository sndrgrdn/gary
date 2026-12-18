#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::time::Duration;

use gary_types::{
    CapabilityName, ColorError, ColorExpr, DisplayId, DisplayInfo, Hotkey, Instant, KeyName,
    MediaKey, Modifiers, NotchRange, Permission, PluginId, PluginKind, Point, Rect, RestartBudget,
    RestartOutcome, Rgba, ScreenSelector, Size, SurfaceAddress, SurfaceName, Topic,
    TopicCapability, WallTime,
};
use tear_pbt::prelude::*;

fn segment_gen() -> Gen<String> {
    let first = gens::constant_from([
        'a', 'b', 'c', 'd', 'e', 'f', 'g', 'm', 'x', 'z', '0', '1', '9',
    ]);
    let rest = gens::vec(
        gens::constant_from([
            'a', 'b', 'c', 'd', 'e', 'f', 'g', 'm', 'x', 'z', '0', '1', '9', '-',
        ]),
        0..=10,
    );
    gens::tuple((first, rest)).map(|(f, rs)| {
        let mut s = String::with_capacity(rs.len() + 1);
        s.push(f);
        for c in rs {
            s.push(c);
        }
        s
    })
}

fn plugin_id_gen() -> Gen<PluginId> {
    gens::vec(segment_gen(), 2..=4).map(|parts| {
        PluginId::parse(&parts.join("."))
            .unwrap_or_else(|_| PluginId::parse("user.plugin").expect("valid"))
    })
}

fn surface_name_gen() -> Gen<SurfaceName> {
    gens::tuple((gens::bool_with_prob(0.3), segment_gen())).map(|(is_main, seg)| {
        if is_main {
            SurfaceName::main()
        } else {
            SurfaceName::parse(&seg).unwrap_or_else(|_| SurfaceName::main())
        }
    })
}

fn surface_address_gen() -> Gen<SurfaceAddress> {
    gens::tuple((plugin_id_gen(), surface_name_gen())).map(|(p, s)| SurfaceAddress::new(p, s))
}

fn topic_gen() -> Gen<Topic> {
    let topic_caps: Vec<TopicCapability> = CapabilityName::ALL
        .into_iter()
        .filter_map(|c| TopicCapability::new(c).ok())
        .collect();
    gens::tuple((
        gens::bool(),
        gens::usize_range(0..=(topic_caps.len() - 1)),
        plugin_id_gen(),
    ))
    .map(move |(is_cap, idx, pid)| {
        if is_cap {
            Topic::Capability(topic_caps[idx])
        } else {
            Topic::Plugin(pid)
        }
    })
}

fn hotkey_gen() -> Gen<Hotkey> {
    let keys = gens::constant_from([
        "a", "z", "0", "9", "space", "return", "escape", "tab", "f1", "f12", "left", "up",
    ]);
    gens::tuple((gens::u8_range(1..=15), keys)).map(|(bits, raw)| {
        let mut mods = Modifiers::NONE;
        if bits & 1 != 0 {
            mods = mods.union(Modifiers::CMD);
        }
        if bits & 2 != 0 {
            mods = mods.union(Modifiers::CTRL);
        }
        if bits & 4 != 0 {
            mods = mods.union(Modifiers::ALT);
        }
        if bits & 8 != 0 {
            mods = mods.union(Modifiers::SHIFT);
        }
        let key = KeyName::parse(raw).expect("valid key");
        Hotkey::new(mods, key).expect("non-empty modifiers")
    })
}

fn rgba_gen() -> Gen<Rgba> {
    gens::tuple((
        gens::u8_range(0..=255),
        gens::u8_range(0..=255),
        gens::u8_range(0..=255),
        gens::u8_range(0..=255),
    ))
    .map(|(r, g, b, a)| Rgba::from_u8(r, g, b, a))
}

fn display_info_gen(index: usize) -> Gen<DisplayInfo> {
    gens::tuple((
        gens::u32_range(800..=5120),
        gens::u32_range(600..=2880),
        gens::u32_range(24..=48),
        gens::bool(),
        gens::u32_range(60..=140),
        gens::constant_from([60u32, 120u32]),
    ))
    .map(move |(w, h, band, has_notch, half, rr)| {
        let wf = f64::from(w);
        let hf = f64::from(h);
        let notch = if has_notch {
            let hf_n = f64::from(half);
            NotchRange::new((wf * 0.5 - hf_n).max(0.0), (wf * 0.5 + hf_n).min(wf))
        } else {
            None
        };
        DisplayInfo {
            id: DisplayId::parse(format!("display-{index}")).expect("valid display id"),
            index,
            frame: Rect {
                origin: Point::ZERO,
                size: Size::new(wf, hf),
            },
            band: f64::from(band),
            notch,
            refresh_rate: rr,
        }
    })
}

#[tear_pbt::test]
fn plugin_id_display_roundtrips() {
    property(plugin_id_gen(), |_cx, id| {
        prop_assert_eq!(PluginId::parse(&id.to_string()), Ok(id));
    })
    .check();
}

#[tear_pbt::test]
fn plugin_id_rejects_single_segment_and_uppercase() {
    property(gens::string().min_len(0).max_len(40), |_cx, raw| {
        let valid_expected = raw.len() <= PluginId::MAX_LEN
            && raw.split('.').count() >= 2
            && raw.split('.').all(|seg| {
                let b = seg.as_bytes();
                !b.is_empty()
                    && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
                    && b.iter()
                        .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            });
        prop_assert_eq!(PluginId::parse(&raw).is_ok(), valid_expected);
    })
    .check();
}

#[tear_pbt::test]
fn surface_address_display_and_json_roundtrip() {
    property(surface_address_gen(), |_cx, addr| {
        let text = addr.to_string();
        prop_assert_eq!(SurfaceAddress::parse(&text), Ok(addr.clone()));
        let json = serde_json::to_string(&addr).expect("serialize");
        let from_json: SurfaceAddress = serde_json::from_str(&json).expect("deserialize");
        prop_assert_eq!(from_json, addr.clone());
        if addr.surface.is_main() {
            prop_assert!(!text.contains(':'));
        } else {
            prop_assert!(text.contains(':'));
        }
    })
    .check();
}

#[tear_pbt::test]
fn surface_address_rejects_extra_colons_and_empty_parts() {
    property(
        gens::tuple((plugin_id_gen(), surface_name_gen())),
        |_cx, (a, s)| {
            prop_assert!(SurfaceAddress::parse(&format!("{a}:{s}:extra")).is_err());
            prop_assert!(SurfaceAddress::parse(&format!(":{s}")).is_err());
            prop_assert!(SurfaceAddress::parse(&format!("{a}:")).is_err());
        },
    )
    .check();
}

#[tear_pbt::test]
fn plugin_kind_roundtrips() {
    property(gens::constant_from(PluginKind::ALL), |_cx, kind| {
        prop_assert_eq!(PluginKind::parse(kind.as_str()), Ok(kind));
        prop_assert_eq!(
            kind.hides_on_unhandled_key("escape"),
            matches!(kind, PluginKind::Menu | PluginKind::Overlay)
        );
    })
    .check();
}

#[tear_pbt::test]
fn capability_and_permission_roundtrip() {
    property(
        gens::tuple((
            gens::constant_from(CapabilityName::ALL),
            gens::constant_from(Permission::ALL),
        )),
        |_cx, (cap, perm)| {
            prop_assert_eq!(CapabilityName::parse(cap.as_str()), Ok(cap));
            prop_assert_eq!(TopicCapability::new(cap).is_ok(), cap.has_topic());
            prop_assert_eq!(Permission::parse(perm.as_str()), Ok(perm));
        },
    )
    .check();
}

#[tear_pbt::test]
fn topic_roundtrips_display_and_json() {
    property(topic_gen(), |_cx, topic| {
        prop_assert_eq!(Topic::parse(&topic.to_string()), Ok(topic.clone()));
        let json = serde_json::to_string(&topic).expect("serialize");
        let from_json: Topic = serde_json::from_str(&json).expect("deserialize");
        prop_assert_eq!(from_json, topic);
    })
    .check();
}

#[tear_pbt::test]
fn hotkey_and_media_key_roundtrip() {
    property(
        gens::tuple((hotkey_gen(), gens::constant_from(MediaKey::ALL))),
        |_cx, (hk, mk)| {
            prop_assert_eq!(Hotkey::parse(&hk.to_string()), Ok(hk));
            let json = serde_json::to_string(&hk).expect("serialize");
            let from_json: Hotkey = serde_json::from_str(&json).expect("deserialize");
            prop_assert_eq!(from_json, hk);
            prop_assert_eq!(MediaKey::parse(mk.as_str()), Ok(mk));
        },
    )
    .check();
}

#[tear_pbt::test]
fn hotkey_rejects_duplicate_modifiers_missing_modifiers_and_whitespace() {
    property(
        gens::constant_from(["a", "space", "return", "f1"]),
        |_cx, key| {
            prop_assert!(Hotkey::parse(key).is_err());
            prop_assert!(Hotkey::parse(&format!("cmd+cmd+{key}")).is_err());
            prop_assert!(Hotkey::parse(&format!("hyper+ctrl+{key}")).is_err());
            prop_assert!(Hotkey::parse(&format!("ctrl + {key}")).is_err());
            prop_assert!(Hotkey::new(Modifiers::NONE, KeyName::parse(key).expect("key")).is_none());
        },
    )
    .check();
}

#[tear_pbt::test]
fn rgba_hex_and_serde_clamping() {
    let finite = gens::f64();
    property(
        gens::tuple((
            rgba_gen(),
            finite.clone(),
            finite.clone(),
            finite.clone(),
            finite,
        )),
        |_cx, (color, r, g, b, a)| {
            let hex = color.to_hex();
            let parsed = Rgba::parse_hex(&hex).expect("hex from to_hex must parse");
            prop_assert!((parsed.r() - color.r()).abs() < 1e-9);
            prop_assert!((parsed.g() - color.g()).abs() < 1e-9);
            prop_assert!((parsed.b() - color.b()).abs() < 1e-9);
            prop_assert!((parsed.a() - color.a()).abs() < 1e-9);

            let raw = serde_json::json!({ "r": r, "g": g, "b": b, "a": a }).to_string();
            let de: Rgba = serde_json::from_str(&raw).expect("finite floats clamp");
            prop_assert!((0.0..=1.0).contains(&de.r()));
            prop_assert!((0.0..=1.0).contains(&de.g()));
            prop_assert!((0.0..=1.0).contains(&de.b()));
            prop_assert!((0.0..=1.0).contains(&de.a()));
            prop_assert!((0.0..=1.0).contains(&de.relative_luminance()));
        },
    )
    .check();
}

#[tear_pbt::test]
fn contrast_ratio_symmetric_and_bounded() {
    property(gens::tuple((rgba_gen(), rgba_gen())), |_cx, (a, b)| {
        let ab = a.contrast_ratio(b);
        let ba = b.contrast_ratio(a);
        prop_assert!((ab - ba).abs() < 1e-12);
        prop_assert!((1.0..=21.0001).contains(&ab));
    })
    .check();
}

#[tear_pbt::test]
fn ensure_contrast_reaches_aaa_and_handles_nan_target() {
    property(
        gens::tuple((rgba_gen(), rgba_gen())),
        |_cx, (fg, bg_raw)| {
            let bg = bg_raw.with_alpha(1.0);
            prop_assert_eq!(fg.ensure_contrast(bg, f64::NAN), fg);
            prop_assert_eq!(fg.ensure_contrast(bg, 0.5), fg);
            let target = 7.0;
            let adjusted = fg.ensure_contrast(bg, target);
            let best_possible = Rgba::WHITE
                .contrast_ratio(bg)
                .max(Rgba::BLACK.contrast_ratio(bg));
            if best_possible >= target {
                prop_assert!(
                    adjusted.contrast_ratio(bg) + 1e-4 >= target,
                    "adjusted contrast {} < target {} (best {})",
                    adjusted.contrast_ratio(bg),
                    target,
                    best_possible
                );
            }
            prop_assert!((adjusted.a() - fg.a()).abs() < 1e-12);
        },
    )
    .check();
}

#[tear_pbt::test]
fn color_expr_respects_max_depth() {
    property(gens::usize_range(0..=24), |_cx, depth| {
        let mut expr = String::from("#112233");
        for _ in 0..depth {
            expr = format!("lighten({expr}, 0.1)");
        }
        let parsed = ColorExpr::parse(&expr);
        if depth <= ColorExpr::MAX_DEPTH {
            let mut tokens = BTreeMap::new();
            tokens.insert("accent".to_owned(), Rgba::WHITE);
            prop_assert!(parsed.and_then(|e| e.evaluate(&tokens)).is_ok());
        } else {
            prop_assert_eq!(parsed, Err(ColorError::MaxDepthExceeded));
        }
    })
    .check();
}

#[tear_pbt::test]
fn wall_time_saturating_add_matches_i128_oracle() {
    property(
        gens::tuple((
            gens::i64_range(i64::MIN..=i64::MAX),
            gens::u64_range(0..=u64::MAX),
            gens::u32_range(0..=999_999_999),
        )),
        |_cx, (base, secs, nanos)| {
            let dur = Duration::new(secs, nanos);
            let got = WallTime::from_micros(base).saturating_add(dur).as_micros();
            let expected = (i128::from(base)
                + (i128::from(secs) * 1_000_000 + i128::from(nanos / 1000)))
            .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
            prop_assert_eq!(got, expected);
        },
    )
    .check();
}

#[tear_pbt::test]
fn screen_selector_main_agrees_with_index_zero_across_permutations() {
    property(
        gens::tuple((
            display_info_gen(0),
            display_info_gen(1),
            display_info_gen(2),
            gens::bool(),
        )),
        |_cx, (d0, d1, d2, flip)| {
            let perm = if flip {
                vec![d2, d1, d0]
            } else {
                vec![d1, d0, d2]
            };
            let main = ScreenSelector::Main.select(&perm, None);
            let idx0 = ScreenSelector::Index(0).select(&perm, None);
            prop_assert_eq!(main.clone(), idx0);
            prop_assert_eq!(main.len(), 1);
            prop_assert!(main[0].is_main());
        },
    )
    .check();
}

#[tear_pbt::test]
fn display_attachment_ignores_off_display_and_nan_and_is_idempotent() {
    property(display_info_gen(0), |_cx, display| {
        let nan_rect = Rect::new(f64::NAN, 0.0, 10.0, 10.0);
        prop_assert!(display.attachment(nan_rect).origin.x.is_nan());

        let off_right = Rect::new(
            display.frame.max_x() + 50.0,
            display.frame.max_y() - 5.0,
            20.0,
            10.0,
        );
        prop_assert_eq!(display.attachment(off_right), off_right);

        let above = Rect::new(10.0, display.frame.max_y() + 10.0, 20.0, 10.0);
        prop_assert_eq!(display.attachment(above), above);

        let inside_band = Rect::new(20.0, display.frame.max_y() - display.band + 1.0, 40.0, 12.0);
        let snapped = display.attachment(inside_band);
        prop_assert_eq!(snapped.size.height, display.band);
        prop_assert_eq!(display.attachment(snapped), snapped);
    })
    .check();
}

#[tear_pbt::test]
fn restart_budget_holds_invariants_under_arbitrary_monotonic_and_backwards_timestamps() {
    let step_gen = gens::tuple((gens::u8_range(0..=4), gens::u64_range(0..=10_000_000)));
    property(
        gens::tuple((
            gens::usize_range(1..=10),
            gens::u64_range(0..=120),
            gens::vec(step_gen, 1..=30),
        )),
        |_cx, (limit, secs, steps)| {
            let nz = NonZeroUsize::new(limit).unwrap_or(NonZeroUsize::MIN);
            let mut budget = RestartBudget::new(nz, Duration::from_secs(secs));
            for (op, ms) in steps {
                let ts = Instant::from_millis(ms);
                match op {
                    0..=2 => match budget.record(ts) {
                        RestartOutcome::Allow { failures_in_window } => {
                            prop_assert!(failures_in_window < budget.limit());
                        }
                        RestartOutcome::Exhausted { failures_in_window } => {
                            prop_assert_eq!(failures_in_window, budget.limit());
                        }
                    },
                    3 => prop_assert!(budget.count_at(ts) <= budget.limit()),
                    _ => budget.reset(),
                }
                prop_assert!(budget.check_invariants().is_ok());
            }
        },
    )
    .check();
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

#[tear_pbt::test]
fn rect_valid_guarantees_finite_max_bounds_and_contains_origin() {
    let any_f64 = gens::f64().allow_nan(true).allow_infinity(true);
    property(
        gens::tuple((any_f64.clone(), any_f64.clone(), any_f64.clone(), any_f64)),
        |_cx, (x, y, w, h)| {
            let r = Rect::new(x, y, w, h);
            if r.is_valid() {
                prop_assert!(
                    r.max_x().is_finite(),
                    "valid rect must have finite max_x: {r:?}"
                );
                prop_assert!(
                    r.max_y().is_finite(),
                    "valid rect must have finite max_y: {r:?}"
                );
                prop_assert!(
                    r.contains(r.origin),
                    "valid rect must contain its origin: {r:?}"
                );
            }
        },
    )
    .example((1e308, 0.0, 1e308, 10.0))
    .example((0.0, 1e308, 10.0, 1e308))
    .check();
}
