#![forbid(unsafe_code)]

use std::time::Instant;

use std::hint::black_box;
use std::process::{Command, Stdio};

use gary_macos::MacosPlatform;
use gary_types::{F18_KEYCODE, HyperKeyEvent, HyperKeyGate, HyperKeySpec, Platform};
use objc2_app_kit::NSRunningApplication;
use objc2_foundation::NSString;

#[allow(clippy::disallowed_methods)]
fn time_us<F: FnMut()>(iters: usize, mut f: F) -> (f64, f64) {
    let mut samples = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t0 = Instant::now();
        f();
        samples.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
    }
    samples.sort_by(f64::total_cmp);
    (
        samples[samples.len() / 2],
        samples[(samples.len() * 95) / 100],
    )
}

#[test]
#[ignore = "run explicitly with --release -- --ignored --nocapture"]
fn bench_macos_platform_readers() {
    let p = MacosPlatform::new();
    let (wifi_p50, wifi_p95) = time_us(10, || {
        let _ = p.wifi_snapshot();
    });
    let (clip_p50, clip_p95) = time_us(100, || {
        let _ = p.clipboard_snapshot();
    });
    let (focus_p50, focus_p95) = time_us(100, || {
        let _ = p.focus_snapshot();
    });
    let (apps_p50, apps_p95) = time_us(50, || {
        let _ = p.apps_snapshot();
    });
    let (audio_p50, audio_p95) = time_us(50, || {
        let _ = p.audio_snapshot();
    });
    let (bat_p50, bat_p95) = time_us(50, || {
        let _ = p.battery_snapshot();
    });
    let (sess_p50, sess_p95) = time_us(100, || {
        let _ = p.session_snapshot();
    });
    let (sys_p50, sys_p95) = time_us(100, || {
        let _ = p.system_snapshot();
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "wifi_snapshot_us": { "p50": wifi_p50, "p95": wifi_p95 },
            "clipboard_snapshot_us": { "p50": clip_p50, "p95": clip_p95 },
            "focus_snapshot_us": { "p50": focus_p50, "p95": focus_p95 },
            "apps_snapshot_us": { "p50": apps_p50, "p95": apps_p95 },
            "audio_snapshot_us": { "p50": audio_p50, "p95": audio_p95 },
            "battery_snapshot_us": { "p50": bat_p50, "p95": bat_p95 },
            "session_snapshot_us": { "p50": sess_p50, "p95": sess_p95 },
            "system_snapshot_us": { "p50": sys_p50, "p95": sys_p95 },
        }))
        .unwrap_or_default()
    );
}

#[test]
#[ignore = "run explicitly with --release -- --ignored --nocapture"]
#[allow(clippy::disallowed_methods)]
fn bench_hyper_and_app_shortcuts() {
    let p = MacosPlatform::new();

    let mut gate = HyperKeyGate::new(HyperKeySpec::default());
    let (pass_p50_ns, pass_p95_ns) = time_us(200, || {
        for i in 0u64..1_000 {
            let d = gate.decide(
                HyperKeyEvent::KeyDown {
                    keycode: 0x00,
                    autorepeat: false,
                },
                0,
                i * 1_000_000,
            );
            black_box(d);
        }
    });

    let (chord_p50_ns, chord_p95_ns) = time_us(200, || {
        for i in 0u64..1_000 {
            let t = i * 4_000_000;
            black_box(gate.decide(
                HyperKeyEvent::KeyDown {
                    keycode: F18_KEYCODE,
                    autorepeat: false,
                },
                0,
                t,
            ));
            black_box(gate.decide(
                HyperKeyEvent::KeyDown {
                    keycode: 0x24,
                    autorepeat: false,
                },
                0,
                t + 1_000_000,
            ));
            black_box(gate.decide(HyperKeyEvent::KeyUp { keycode: 0x24 }, 0, t + 2_000_000));
            black_box(gate.decide(
                HyperKeyEvent::KeyUp {
                    keycode: F18_KEYCODE,
                },
                0,
                t + 3_000_000,
            ));
        }
    });

    let (scan_p50, scan_p95) = time_us(50, || {
        black_box(p.apps_snapshot());
    });

    let finder_id = NSString::from_str("com.apple.finder");
    let (direct_p50, direct_p95) = time_us(200, || {
        let arr = NSRunningApplication::runningApplicationsWithBundleIdentifier(&finder_id);
        black_box(arr.count());
    });

    let (spawn_p50, spawn_p95) = time_us(20, || {
        drop(
            Command::new("/usr/bin/open")
                .arg("-h")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status(),
        );
    });

    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "hyper_passthrough_ns_per_event": { "p50": pass_p50_ns, "p95": pass_p95_ns },
            "hyper_chord_4events_ns_per_chord": { "p50": chord_p50_ns, "p95": chord_p95_ns },
            "apps_full_scan_us": { "p50": scan_p50, "p95": scan_p95 },
            "apps_direct_bundle_lookup_us": { "p50": direct_p50, "p95": direct_p95 },
            "usr_bin_open_spawn_us": { "p50": spawn_p50, "p95": spawn_p95 },
        }))
        .unwrap_or_default()
    );
}
