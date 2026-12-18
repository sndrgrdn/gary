#![forbid(unsafe_code)]

use std::time::Instant;

use gary_macos::MacosPlatform;
use gary_types::Platform;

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
