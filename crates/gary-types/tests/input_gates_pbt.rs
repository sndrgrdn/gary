//! Independent adversarial Tear property tests for `HyperKeyGate`, `MediaKeyGate`,
//! `TopicPayload` serialization equivalence, and `Arc<str>` identifier validation.

use std::collections::BTreeSet;
use std::sync::Arc;

use gary_types::platform::{
    AppsSnapshot, AudioSnapshot, AwakeMode, BatterySnapshot, BluetoothSnapshot, BrightnessSnapshot,
    ClipboardSnapshot, DockSnapshot, FocusSnapshot, NowPlayingSnapshot, SessionSnapshot,
    SystemSnapshot, WeatherHour, WeatherSnapshot, WifiSnapshot,
};
use gary_types::{
    CAPS_LOCK_KEYCODE, ClockSnapshot, DisplayId, DisplayInfo, HID_USAGE_CAPS_LOCK, HID_USAGE_F18,
    HyperKeyDecision, HyperKeyEvent, HyperKeyGate, HyperKeyMapping, HyperKeySpec, HyperKeyTap,
    HyperKeyTrigger, KeyName, MediaKey, MediaKeyGate, ModifierSide, Modifiers, PluginId, Rect,
    SurfaceAddress, SurfaceName, TopicPayload, hyper_flags,
};
use serde_json::{Value, json};
use tear_pbt::prelude::*;

const HOSTILE_IDS: &[&str] = &[
    "",
    "single",
    "a..b",
    ".a.b",
    "a.b.",
    "a.-b",
    "A.b",
    "a.b\0c",
    "cg-",
    "cg-+1",
    "cg--1",
    "cg-4294967296",
    "cg-99999999999999999999",
    "CG-7",
    "disp\u{00A0}1",
    "disp\x7f",
];

fn gen_key_name() -> Gen<&'static str> {
    let names = KeyName::ALL_NAMES;
    gens::usize_range(0..=(names.len() - 1)).map(move |i| names[i])
}

fn gen_trigger() -> Gen<HyperKeyTrigger> {
    let side = gens::usize_range(0..=(ModifierSide::ALL.len() - 1)).map(|i| ModifierSide::ALL[i]);
    gens::one_of([
        gens::constant(HyperKeyTrigger::CapsLock),
        side.map(HyperKeyTrigger::Side),
        gen_key_name()
            .map(|n| KeyName::parse(n).map_or(HyperKeyTrigger::CapsLock, HyperKeyTrigger::Key)),
    ])
}

fn gen_spec() -> Gen<HyperKeySpec> {
    let tap = gens::one_of([
        gens::constant(None),
        gens::constant(Some(HyperKeyTap::CapsLock)),
        gen_key_name().map(|n| KeyName::parse(n).ok().map(HyperKeyTap::Key)),
    ]);
    let mods = gens::bool().map(|s| {
        if s {
            Modifiers::HYPER.union(Modifiers::SHIFT)
        } else {
            Modifiers::HYPER
        }
    });
    let thresh = gens::one_of([
        gens::constant(0u64),
        gens::constant(1),
        gens::u64_range(2..=500),
        gens::constant(u64::MAX / 1_000_000),
        gens::constant(u64::MAX),
    ]);
    gens::tuple((gen_trigger(), tap, mods, thresh)).map(|(trigger, tap, modifiers, ms)| {
        HyperKeySpec {
            trigger,
            tap,
            modifiers,
            tap_threshold_ms: ms,
        }
    })
}

fn trigger_ev(tr: HyperKeyTrigger, down: bool, flags: u64) -> (HyperKeyEvent, u64) {
    match tr {
        HyperKeyTrigger::Side(s) => {
            let (own, _, log) = s.flag_bits();
            let f = if down {
                flags | own | log
            } else {
                flags & !own
            };
            (
                HyperKeyEvent::FlagsChanged {
                    keycode: s.keycode(),
                },
                f,
            )
        }
        t if down => (
            HyperKeyEvent::KeyDown {
                keycode: t.keycode(),
                autorepeat: false,
            },
            flags,
        ),
        t => (
            HyperKeyEvent::KeyUp {
                keycode: t.keycode(),
            },
            flags,
        ),
    }
}

fn send_tr(g: &mut HyperKeyGate, down: bool, flags: u64, at_ns: u64) -> HyperKeyDecision {
    let (ev, f) = trigger_ev(g.spec().trigger, down, flags);
    g.decide(ev, f, at_ns)
}

#[derive(Debug, Clone)]
enum Step {
    Trigger(bool, u64, u64),
    Repeat(u64, u64),
    Other(bool, u16, u64, u64),
    Caps(bool, u64, u64),
    SetSpec(HyperKeySpec),
    LetGo,
}

#[tear_pbt::test]
fn hyperkey_tap_hold_boundaries_and_chord_cancellation() {
    let flags = gens::u64_range(0..=0x00FF_FFFF);
    let since = gens::one_of([
        gens::u64_range(0..=10_000_000_000),
        gens::constant(u64::MAX - 10),
    ]);
    property((gen_spec(), flags, since, gen_key_name()), |_cx, (spec, f, t0, kname)| {
        let ck = KeyName::parse(kname).expect("key");
        let cutoff = t0.saturating_add(spec.tap_threshold_ms.saturating_mul(1_000_000));
        if cutoff > t0 {
            let mut g = HyperKeyGate::new(spec);
            let (_, pf) = trigger_ev(spec.trigger, true, f);
            let base = match spec.trigger {
                HyperKeyTrigger::Side(_) => spec.trigger.stripping(pf),
                _ => spec.trigger.stripping(pf & !hyper_flags::FUNCTION),
            };
            let shift = if spec.modifiers.contains(Modifiers::SHIFT) { hyper_flags::SHIFT } else { 0 };
            prop_assert_eq!(send_tr(&mut g, true, f, t0), HyperKeyDecision::Modifier(base | hyper_flags::HYPER | shift));
            prop_assert!(g.is_held() && g.check_invariants().is_ok());
            let up = send_tr(&mut g, false, f, cutoff - 1);
            prop_assert!(!g.is_held() && g.check_invariants().is_ok());
            match spec.tap {
                Some(t) => prop_assert!(matches!(up, HyperKeyDecision::Tap { tap, .. } if tap == t)),
                None => prop_assert!(matches!(up, HyperKeyDecision::Modifier(_))),
            }
        }
        let mut g = HyperKeyGate::new(spec);
        let _ = send_tr(&mut g, true, f, t0);
        prop_assert!(matches!(send_tr(&mut g, false, f, cutoff), HyperKeyDecision::Modifier(_)));
        prop_assert!(!g.is_held() && g.check_invariants().is_ok());
        if ck.keycode() != spec.trigger.keycode() {
            let mut g = HyperKeyGate::new(spec);
            let _ = send_tr(&mut g, true, f, t0);
            let ev = HyperKeyEvent::KeyDown { keycode: ck.keycode(), autorepeat: false };
            prop_assert!(matches!(g.decide(ev, f, t0), HyperKeyDecision::Flags(o) if (o & hyper_flags::HYPER) == hyper_flags::HYPER));
            prop_assert!(matches!(send_tr(&mut g, false, f, t0), HyperKeyDecision::Modifier(_)));
            prop_assert!(!g.is_held() && g.check_invariants().is_ok());
        }
    }).check();
}

#[tear_pbt::test]
fn hyperkey_random_interleavings_set_spec_and_loopback() {
    let f = gens::u64_range(0..=0x00FF_FFFF);
    let at = gens::one_of([
        gens::u64_range(0..=5_000_000_000),
        gens::u64_range((u64::MAX - 500)..=u64::MAX),
    ]);
    let step = gens::one_of([
        gens::tuple((gens::bool(), f.clone(), at.clone())).map(|(d, a, b)| Step::Trigger(d, a, b)),
        gens::tuple((f.clone(), at.clone())).map(|(a, b)| Step::Repeat(a, b)),
        gens::tuple((
            gens::bool(),
            gens::u16_range(0..=127),
            f.clone(),
            at.clone(),
        ))
        .map(|(d, k, a, b)| Step::Other(d, k, a, b)),
        gens::tuple((gens::bool(), f, at)).map(|(b, a, t)| Step::Caps(b, a, t)),
        gen_spec().map(Step::SetSpec),
        gens::constant(Step::LetGo),
    ]);
    property(
        (gen_spec(), gens::vec(step, 0..=40), gens::bool()),
        |_cx, (init, steps, use_let_go)| {
            let mut g = HyperKeyGate::new(init);
            prop_assert!(g.check_invariants().is_ok());
            for s in steps {
                match s {
                    Step::Trigger(down, fl, t) => {
                        let _ = send_tr(&mut g, down, fl, t);
                        if !down {
                            prop_assert!(!g.is_held());
                        }
                    }
                    Step::Repeat(fl, t)
                        if !matches!(g.spec().trigger, HyperKeyTrigger::Side(_)) =>
                    {
                        let held = g.is_held();
                        let ev = HyperKeyEvent::KeyDown {
                            keycode: g.spec().trigger.keycode(),
                            autorepeat: true,
                        };
                        prop_assert_eq!(g.decide(ev, fl, t), HyperKeyDecision::Drop);
                        prop_assert_eq!(g.is_held(), held);
                    }
                    Step::Repeat(_, _) => {}
                    Step::Other(true, k, fl, t) => {
                        let _ = g.decide(
                            HyperKeyEvent::KeyDown {
                                keycode: k,
                                autorepeat: false,
                            },
                            fl,
                            t,
                        );
                    }
                    Step::Other(false, k, fl, t) => {
                        let _ = g.decide(HyperKeyEvent::KeyUp { keycode: k }, fl, t);
                    }
                    Step::Caps(bit, fl, t) => {
                        let m = if bit {
                            fl | hyper_flags::CAPS_LOCK
                        } else {
                            fl & !hyper_flags::CAPS_LOCK
                        };
                        let _ = g.decide(
                            HyperKeyEvent::FlagsChanged {
                                keycode: CAPS_LOCK_KEYCODE,
                            },
                            m,
                            t,
                        );
                    }
                    Step::SetSpec(next) => {
                        let (prev, held) = (g.spec(), g.is_held());
                        g.set_spec(next);
                        prop_assert_eq!(g.spec(), next);
                        prop_assert_eq!(
                            g.is_held(),
                            held && prev.trigger == next.trigger && prev.tap == next.tap
                        );
                    }
                    Step::LetGo => {
                        let held = g.is_held();
                        prop_assert_eq!(g.let_go(), held);
                        prop_assert!(!g.is_held());
                    }
                }
                prop_assert!(g.check_invariants().is_ok());
            }
            let mut lb = HyperKeyGate::new(HyperKeySpec {
                trigger: init.trigger,
                tap: Some(HyperKeyTap::CapsLock),
                modifiers: Modifiers::HYPER,
                tap_threshold_ms: 200,
            });
            let _ = send_tr(&mut lb, true, 0, 1_000);
            prop_assert!(matches!(
                send_tr(&mut lb, false, 0, 1_000),
                HyperKeyDecision::Tap {
                    tap: HyperKeyTap::CapsLock,
                    ..
                }
            ));
            let want = if init.trigger.is_caps_lock() {
                HyperKeyDecision::Remap
            } else {
                HyperKeyDecision::Pass
            };
            let ev = HyperKeyEvent::FlagsChanged {
                keycode: CAPS_LOCK_KEYCODE,
            };
            if use_let_go {
                prop_assert!(!lb.let_go());
                prop_assert_eq!(lb.decide(ev, hyper_flags::CAPS_LOCK, 2_000), want);
            } else {
                prop_assert_eq!(
                    lb.decide(ev, hyper_flags::CAPS_LOCK, 2_000),
                    HyperKeyDecision::Pass
                );
                prop_assert_eq!(lb.decide(ev, hyper_flags::CAPS_LOCK, 3_000), want);
            }
            prop_assert!(lb.check_invariants().is_ok());
        },
    )
    .check();
}

#[tear_pbt::test]
fn hyperkey_claim_restore_and_media_key_gate_invariants() {
    let u = gens::one_of([
        gens::constant(HID_USAGE_CAPS_LOCK),
        gens::constant(HID_USAGE_F18),
        gens::u64_range(0x7_0000_0001..=0x7_0000_00E7),
    ]);
    let map = gens::tuple((u.clone(), u)).map(|(source, destination)| HyperKeyMapping {
        source,
        destination,
    });
    let mk = gens::usize_range(0..=(MediaKey::ALL.len() - 1)).map(|i| MediaKey::ALL[i]);
    let mstep = gens::tuple((gens::u8_range(0..=2), mk, gens::bool()));
    property(
        (gens::vec(map, 0..=10), gens::vec(mstep, 0..=48)),
        |_cx, (mappings, steps)| {
            let caps: Vec<_> = mappings
                .iter()
                .copied()
                .filter(|m| m.is_caps_lock())
                .collect();
            let other: Vec<_> = mappings
                .iter()
                .copied()
                .filter(|m| !m.is_caps_lock())
                .collect();
            match HyperKeyMapping::claim_caps_lock(&mappings) {
                None => prop_assert_eq!(caps.as_slice(), [HyperKeyMapping::CAPS_LOCK_TO_F18]),
                Some((claimed, replaced)) => {
                    prop_assert!(HyperKeyMapping::claim_caps_lock(&claimed).is_none());
                    let rest =
                        HyperKeyMapping::restore_caps_lock(&claimed, &replaced).expect("restore");
                    prop_assert_eq!(
                        rest.iter()
                            .copied()
                            .filter(|m| !m.is_caps_lock())
                            .collect::<Vec<_>>(),
                        other
                    );
                    prop_assert_eq!(
                        rest.iter()
                            .copied()
                            .filter(|m| m.is_caps_lock())
                            .collect::<Vec<_>>(),
                        replaced
                    );
                    let mut bad = claimed;
                    bad.push(HyperKeyMapping {
                        source: HID_USAGE_CAPS_LOCK,
                        destination: 0x7_0000_0029,
                    });
                    prop_assert!(HyperKeyMapping::restore_caps_lock(&bad, &[]).is_none());
                }
            }
            let mut gate = MediaKeyGate::new();
            let mut held = BTreeSet::new();
            prop_assert!(gate.check_invariants().is_ok());
            for (op, k, intercepted) in steps {
                match op {
                    0 => {
                        prop_assert_eq!(gate.swallows(k, true, intercepted), intercepted);
                        if intercepted {
                            held.insert(k);
                        }
                    }
                    1 => prop_assert_eq!(gate.swallows(k, false, intercepted), held.remove(&k)),
                    _ => {
                        gate.clear_held();
                        held.clear();
                        for all_k in MediaKey::ALL {
                            prop_assert!(!gate.swallows(all_k, false, true));
                        }
                    }
                }
                prop_assert!(gate.check_invariants().is_ok());
            }
        },
    )
    .check();
}

#[tear_pbt::test]
fn topic_payload_serialize_matches_to_json_and_ids_reject_hostile_inputs() {
    let hostile = gens::one_of([
        gens::string().max_len(140),
        gens::ascii().max_len(140),
        gens::usize_range(0..=(HOSTILE_IDS.len() - 1)).map(|i| HOSTILE_IDS[i].to_owned()),
        gens::constant("a.".to_owned() + &"b".repeat(127)),
        gens::constant("x".repeat(257)),
    ]);
    property(
        (
            gens::u8_range(0..=18),
            hostile,
            gens::bool(),
            gens::u32_range(0..=u32::MAX),
            gens::constant_from([AwakeMode::Off, AwakeMode::System, AwakeMode::Display]),
        ),
        |_cx, (tag, raw, flag, cg, awake_mode)| {
            let s: String = raw.chars().take(16).collect();
            let n = cg % 10_000;
            let t: Arc<str> = Arc::from(format!("{:02}:{:02}", n % 24, n % 60));
            let p = match tag {
                0 => TopicPayload::Apps(Arc::new(AppsSnapshot::default())),
                1 => TopicPayload::Audio(Arc::new(AudioSnapshot::default())),
                2 => TopicPayload::Battery(Arc::new(BatterySnapshot {
                    present: flag,
                    percent: Some(f64::from(n % 101)),
                    charging: !flag,
                    source: s,
                })),
                3 => TopicPayload::Bluetooth(Arc::new(BluetoothSnapshot::default())),
                4 => TopicPayload::Brightness(Arc::new(BrightnessSnapshot::default())),
                5 => TopicPayload::Clipboard(Arc::new(ClipboardSnapshot {
                    count: n as isize,
                    has_text: flag,
                    ..Default::default()
                })),
                7 => TopicPayload::Clock(ClockSnapshot {
                    unix: i64::from(n),
                    hour: i64::from(n % 24),
                    minute: i64::from(n % 60),
                    second: i64::from(n % 60),
                    utc_offset_secs: 0,
                    text: Arc::clone(&t),
                    formatted: t,
                }),
                8 => TopicPayload::Dock(Arc::new(DockSnapshot {
                    autohide: flag,
                    rect: Some(Rect::new(0.0, 0.0, 100.0, 40.0)),
                })),
                9 => TopicPayload::Focus(Arc::new(FocusSnapshot {
                    available: true,
                    active: flag,
                    mode: None,
                    name: Some(s),
                })),
                10 => TopicPayload::NotificationsEmpty,
                11 => TopicPayload::NowPlaying(Arc::new(NowPlayingSnapshot {
                    title: Some(s),
                    is_playing: flag,
                    ..Default::default()
                })),
                12 => TopicPayload::Screen(Arc::new(vec![DisplayInfo {
                    id: DisplayId::parse(format!("cg-{n}")).expect("cg"),
                    index: 0,
                    frame: Rect::new(0.0, 0.0, 1440.0, 900.0),
                    band: 24.0,
                    notch: None,
                    refresh_rate: 120,
                }])),
                13 => TopicPayload::Session(Arc::new(SessionSnapshot {
                    locked: flag,
                    active: !flag,
                })),
                14 => TopicPayload::System(Arc::new(SystemSnapshot {
                    load_1m: 0.5,
                    load_5m: 0.25,
                    load_15m: 0.1,
                    cpu_count: (n as usize) + 1,
                })),
                15 => TopicPayload::Wifi(Arc::new(WifiSnapshot::default())),
                16 => TopicPayload::Weather(Arc::new(WeatherSnapshot {
                    temperature_c: 7.0,
                    weather_code: 2,
                    condition: "PARTLY CLOUDY".to_owned(),
                    place: s,
                    hourly: vec![WeatherHour {
                        hour: (n % 24) as u8,
                        temperature_c: 6.0,
                    }],
                })),
                17 => TopicPayload::Power(awake_mode),
                _ => TopicPayload::from(json!({ "custom": s, "flag": flag })),
            };
            let to_json = p.to_json();
            prop_assert_eq!(serde_json::to_value(&p).expect("ser"), to_json);
            let parsed: Value =
                serde_json::from_str(&serde_json::to_string(&p).expect("str")).expect("de");
            prop_assert_eq!(parsed, to_json);
            if matches!(p, TopicPayload::NotificationsEmpty) {
                prop_assert_eq!(to_json, json!({ "items": [] }));
            }

            let seg_ok = |seg: &str| {
                let b = seg.as_bytes();
                b.first()
                    .is_some_and(|f| f.is_ascii_lowercase() || f.is_ascii_digit())
                    && b.iter()
                        .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            };
            let p_ok = raw.len() <= PluginId::MAX_LEN
                && raw.split('.').count() >= 2
                && raw.split('.').all(seg_ok);
            match PluginId::parse(&raw) {
                Ok(id) => {
                    prop_assert!(p_ok);
                    prop_assert_eq!(
                        serde_json::from_str::<PluginId>(&serde_json::to_string(&id).expect("s"))
                            .expect("d"),
                        id
                    );
                }
                Err(_) => {
                    prop_assert!(!p_ok);
                    prop_assert!(
                        serde_json::from_str::<PluginId>(&serde_json::to_string(&raw).expect("s"))
                            .is_err()
                    );
                }
            }
            let s_ok = !raw.is_empty() && raw.len() <= SurfaceName::MAX_LEN && seg_ok(&raw);
            match SurfaceName::parse(&raw) {
                Ok(name) => {
                    prop_assert!(s_ok && name.is_main() == (raw == "main"));
                    let addr = SurfaceAddress::new(PluginId::parse("acme.test").expect("id"), name);
                    prop_assert_eq!(
                        SurfaceAddress::parse(&addr.to_string()).expect("addr"),
                        addr
                    );
                }
                Err(_) => prop_assert!(!s_ok),
            }
            let d_ok = !raw.is_empty()
                && raw.len() <= 256
                && !raw.chars().any(|c| c.is_control() || c.is_whitespace());
            match DisplayId::parse(raw.clone()) {
                Ok(d) => {
                    prop_assert!(d_ok);
                    let want = raw
                        .strip_prefix("cg-")
                        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
                        .and_then(|v| v.parse::<u32>().ok());
                    prop_assert_eq!(d.cg_id(), want);
                }
                Err(_) => prop_assert!(!d_ok),
            }
            prop_assert_eq!(
                DisplayId::parse(format!("cg-{cg}")).expect("cg").cg_id(),
                Some(cg)
            );
        },
    )
    .check();
}
