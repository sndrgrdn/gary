//! Independent adversarial Tear property tests for `TopicFeedScheduler` and `gary_shell::headless`
//! pixel / color conversion invariants.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use gary_shell::TopicFeedScheduler;
use gary_shell::headless::{bgra_premul_to_straight_rgba, linear_color_to_hex};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    AudioScope, CapabilityName, Instant, NowPlayingSnapshot, Platform, Topic, TopicCapability,
    TopicPayload, WallTime,
};
use rune::Color;
use tear_pbt::prelude::*;

const MUTABLE: [CapabilityName; 4] = [
    CapabilityName::Brightness,
    CapabilityName::NowPlaying,
    CapabilityName::Audio,
    CapabilityName::Bluetooth,
];

fn cap_topic(cap: CapabilityName) -> Option<Topic> {
    TopicCapability::new(cap).ok().map(Topic::Capability)
}

#[derive(Debug, Clone)]
enum FeedOp {
    Start(usize),
    Stop(usize),
    AdvanceMs(u64),
    SetBrightness(u8),
    SetNowPlaying(String),
    SetAudio(u8, bool),
    SetBluetooth(bool),
}

fn snapshot_for(p: &FakePlatform, cap: CapabilityName) -> TopicPayload {
    match cap {
        CapabilityName::Brightness => TopicPayload::Brightness(p.brightness_snapshot().into()),
        CapabilityName::NowPlaying => TopicPayload::NowPlaying(p.now_playing_snapshot().into()),
        CapabilityName::Audio => TopicPayload::Audio(p.audio_snapshot().into()),
        _ => TopicPayload::Bluetooth(p.bluetooth_snapshot().into()),
    }
}

#[tear_pbt::test]
fn scheduler_deduplicates_unchanged_emits_on_mutation_and_resets_on_restart() {
    let idx = gens::usize_range(0..=(MUTABLE.len() - 1));
    let dt = gens::one_of([
        gens::constant(0u64),
        gens::constant(100),
        gens::constant(500),
        gens::constant(1_000),
        gens::constant(2_500),
    ]);
    let op = gens::one_of([
        idx.clone().map(FeedOp::Start),
        idx.map(FeedOp::Stop),
        dt.map(FeedOp::AdvanceMs),
        gens::u8_range(0..=10).map(FeedOp::SetBrightness),
        gens::ascii_printable()
            .max_len(16)
            .map(FeedOp::SetNowPlaying),
        gens::tuple((gens::u8_range(0..=10), gens::bool())).map(|(v, m)| FeedOp::SetAudio(v, m)),
        gens::bool().map(FeedOp::SetBluetooth),
    ]);
    property(gens::vec(op, 1..=50), |_cx, ops| {
        let p = FakePlatform::new();
        let mut sched = TopicFeedScheduler::new();
        let mut now = Instant::from_millis(1_000);
        let wall = WallTime::from_micros(1_700_000_000_000_000);
        let mut active: BTreeSet<CapabilityName> = BTreeSet::new();
        let mut last: BTreeMap<Topic, TopicPayload> = BTreeMap::new();

        for op in ops {
            match op {
                FeedOp::Start(i) => {
                    let cap = MUTABLE[i];
                    let topic = cap_topic(cap).expect("topic");
                    let was_active = !active.insert(cap);
                    sched.start(topic.clone(), now);
                    prop_assert_eq!(sched.active_count(), active.len());
                    for (t, payload) in sched.sample_due(&p, now, wall) {
                        if let Some(prev) = last.get(&t) {
                            prop_assert_ne!(prev, &payload);
                        }
                        last.insert(t, payload);
                    }
                    if !was_active {
                        prop_assert_eq!(last.get(&topic), Some(&snapshot_for(&p, cap)));
                    }
                }
                FeedOp::Stop(i) => {
                    let cap = MUTABLE[i];
                    let topic = cap_topic(cap).expect("topic");
                    active.remove(&cap);
                    last.remove(&topic);
                    sched.stop(&topic);
                    prop_assert_eq!(sched.active_count(), active.len());
                    if active.is_empty() {
                        prop_assert!(sched.next_deadline().is_none());
                    }
                }
                FeedOp::AdvanceMs(ms) => {
                    now = now.saturating_add(Duration::from_millis(ms));
                    for (t, payload) in sched.sample_due(&p, now, wall) {
                        let Topic::Capability(tc) = &t else {
                            prop_assert!(false, "unexpected plugin topic");
                            return;
                        };
                        prop_assert!(active.contains(&tc.get()));
                        if let Some(prev) = last.get(&t) {
                            prop_assert_ne!(prev, &payload);
                        }
                        prop_assert_eq!(&payload, &snapshot_for(&p, tc.get()));
                        last.insert(t, payload);
                    }
                    prop_assert!(sched.sample_due(&p, now, wall).is_empty());
                }
                FeedOp::SetBrightness(s) => {
                    p.set_brightness(None, f32::from(s) / 10.0);
                }
                FeedOp::SetNowPlaying(title) => {
                    p.set_now_playing(NowPlayingSnapshot {
                        title: Some(title),
                        is_playing: true,
                        ..NowPlayingSnapshot::default()
                    });
                }
                FeedOp::SetAudio(v, muted) => {
                    p.set_audio_volume(AudioScope::Output, f32::from(v) / 10.0);
                    p.set_audio_muted(AudioScope::Output, muted);
                }
                FeedOp::SetBluetooth(on) => {
                    p.set_bluetooth_power(on);
                }
            }
        }
        now = now.saturating_add(Duration::from_secs(5));
        let mut seen = BTreeSet::new();
        for (t, payload) in sched.sample_due(&p, now, wall) {
            prop_assert!(seen.insert(t.clone()));
            if let Some(prev) = last.get(&t) {
                prop_assert_ne!(prev, &payload);
            }
            last.insert(t, payload);
        }
        for &cap in &active {
            prop_assert_eq!(
                last.get(&cap_topic(cap).expect("topic")),
                Some(&snapshot_for(&p, cap))
            );
        }
        now = now.saturating_add(Duration::from_secs(5));
        prop_assert!(sched.sample_due(&p, now, wall).is_empty());
    })
    .check();
}

#[tear_pbt::test]
fn scheduler_clock_aligns_to_wall_second_boundary_and_dedups_within_second() {
    let secs = gens::one_of([
        gens::i64_range(-86_400 * 365..=86_400 * 365),
        gens::i64_range(1_700_000_000..=1_900_000_000),
    ]);
    let sub = gens::one_of([
        gens::constant(0i64),
        gens::i64_range(1..=999_000),
        gens::i64_range(999_001..=999_999),
    ]);
    property(
        (secs, sub, gens::u64_range(0..=10_000_000)),
        |_cx, (sec, sub_us, now_ms)| {
            let p = FakePlatform::new();
            let mut sched = TopicFeedScheduler::new();
            let now = Instant::from_millis(now_ms);
            let wall = WallTime::from_micros(sec * 1_000_000 + sub_us);
            sched.start(cap_topic(CapabilityName::Clock).expect("clock"), now);

            let first = sched.sample_due(&p, now, wall);
            prop_assert_eq!(first.len(), 1);
            let TopicPayload::Clock(snap) = &first[0].1 else {
                prop_assert!(false, "expected Clock payload");
                return;
            };
            prop_assert_eq!(snap.unix, sec);
            prop_assert!(
                (0..24).contains(&snap.hour)
                    && (0..60).contains(&snap.minute)
                    && (0..60).contains(&snap.second)
            );
            prop_assert_eq!(
                snap.text.as_ref(),
                format!("{:02}:{:02}", snap.hour, snap.minute)
            );
            prop_assert_eq!(snap.text, snap.formatted);

            let due = sched.next_deadline().expect("clock deadline");
            let delta_us = (due.as_nanos() - now.as_nanos()) / 1_000;
            let submin_us = wall.as_micros().rem_euclid(60_000_000) as u64;
            prop_assert_eq!(delta_us, (60_000_000u64 - submin_us).max(1_000));
            if delta_us > 1 {
                let early = sched.sample_due(
                    &p,
                    Instant::from_nanos(due.as_nanos() - 1),
                    WallTime::from_micros((sec + 60) * 1_000_000),
                );
                prop_assert!(early.is_empty());
            }
            prop_assert!(sched.sample_due(&p, due, wall).is_empty());

            let due2 = sched.next_deadline().expect("next minute deadline");
            let next_min_sec = (sec.div_euclid(60) + 1) * 60;
            let next = sched.sample_due(&p, due2, WallTime::from_micros(next_min_sec * 1_000_000));
            prop_assert_eq!(next.len(), 1);
            prop_assert!(matches!(&next[0].1, TopicPayload::Clock(s) if s.unix == next_min_sec));
        },
    )
    .check();
}

#[tear_pbt::test]
fn bgra_premul_to_straight_rgba_preserves_length_edges_and_alpha() {
    property(gens::bytes_len(0..=129), |_cx, bgra| {
        let rgba = bgra_premul_to_straight_rgba(&bgra);
        prop_assert_eq!(rgba.len(), bgra.len());
        let (src_px, src_rem) = bgra.as_chunks::<4>();
        let (dst_px, dst_rem) = rgba.as_chunks::<4>();
        prop_assert_eq!(dst_rem, src_rem);
        for (&[b, g, r, a], &[ro, go, bo, ao]) in src_px.iter().zip(dst_px.iter()) {
            if a == 0 {
                prop_assert_eq!([ro, go, bo, ao], [0, 0, 0, 0]);
            } else if a == 255 {
                prop_assert_eq!([ro, go, bo, ao], [r, g, b, 255]);
            } else {
                prop_assert_eq!(ao, a);
                for (premul, straight) in [(r, ro), (g, go), (b, bo)] {
                    if premul == 0 {
                        prop_assert_eq!(straight, 0);
                    }
                    if premul >= a {
                        prop_assert_eq!(straight, 255);
                    }
                    if premul <= a {
                        let repremul = ((u32::from(straight) * u32::from(a) + 127) / 255) as u8;
                        prop_assert!(repremul.abs_diff(premul) <= 1);
                    }
                }
            }
        }
    })
    .check();
}

#[tear_pbt::test]
fn bgra_premul_unpremultiply_is_monotonic_per_channel() {
    property(
        (
            gens::u8_range(1..=254),
            gens::u8_range(0..=255),
            gens::u8_range(0..=255),
        ),
        |_cx, (a, x, y)| {
            let (lo, hi) = if x <= y { (x, y) } else { (y, x) };
            let out_lo = bgra_premul_to_straight_rgba(&[lo, lo, lo, a]);
            let out_hi = bgra_premul_to_straight_rgba(&[hi, hi, hi, a]);
            prop_assert!(
                out_lo[0] <= out_hi[0] && out_lo[1] <= out_hi[1] && out_lo[2] <= out_hi[2]
            );
            prop_assert_eq!((out_lo[3], out_hi[3]), (a, a));
        },
    )
    .check();
}

#[tear_pbt::test]
fn linear_color_to_hex_clamps_finite_and_handles_nan_inf_safely() {
    let ch = || {
        gens::one_of([
            gens::f32_range(-5.0..=5.0),
            gens::f32_range(0.0..=1.0),
            gens::constant(-0.0_f32),
            gens::constant(0.0_f32),
            gens::constant(0.003_130_8_f32),
            gens::constant(1.0_f32),
            gens::constant(f32::NAN),
            gens::constant(f32::INFINITY),
            gens::constant(f32::NEG_INFINITY),
        ])
    };
    property((ch(), ch(), ch(), ch()), |_cx, (r, g, b, a)| {
        let hex = linear_color_to_hex(Color { r, g, b, a });
        prop_assert!(hex.starts_with('#'));
        prop_assert!(
            hex.as_bytes()[1..]
                .iter()
                .all(|&c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        );
        let opaque = !a.is_finite() || (a.clamp(0.0, 1.0) * 255.0).round() as u8 == 255;
        if opaque {
            prop_assert_eq!(hex.len(), 7);
        } else {
            prop_assert_eq!(hex.len(), 9);
            prop_assert_ne!(&hex[7..9], "ff");
        }
        for (chan, slice) in [(r, &hex[1..3]), (g, &hex[3..5]), (b, &hex[5..7])] {
            let v = u8::from_str_radix(slice, 16).expect("hex");
            if !chan.is_finite() || chan <= 0.0 {
                prop_assert_eq!(v, 0);
            } else if chan >= 1.0 {
                prop_assert_eq!(v, 255);
            }
        }
    })
    .check();
}

#[tear_pbt::test]
fn linear_color_to_hex_is_monotonic_on_unit_interval() {
    property(
        (gens::f32_range(0.0..=1.0), gens::f32_range(0.0..=1.0)),
        |_cx, (x, y)| {
            let (lo, hi) = if x <= y { (x, y) } else { (y, x) };
            let h_lo = linear_color_to_hex(Color {
                r: lo,
                g: lo,
                b: lo,
                a: 1.0,
            });
            let h_hi = linear_color_to_hex(Color {
                r: hi,
                g: hi,
                b: hi,
                a: 1.0,
            });
            prop_assert!(
                u8::from_str_radix(&h_lo[1..3], 16).expect("hex")
                    <= u8::from_str_radix(&h_hi[1..3], 16).expect("hex")
            );
        },
    )
    .check();
}
