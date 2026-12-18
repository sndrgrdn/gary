#![forbid(unsafe_code)]

use gary_macos::MacosPlatform;
use gary_types::{MediaKey, Platform, SurfaceLayer};

#[test]
fn diagnostics_and_symbols_and_window_level() {
    let platform = MacosPlatform::new();
    assert_eq!(platform.window_level(SurfaceLayer::Notch), 26);
    assert_eq!(
        MacosPlatform::media_key_from_nx_code(16),
        Some(MediaKey::Play)
    );
    let diag = platform.diagnostics();
    assert_eq!(diag.features.len(), 17);
    assert!(diag.features.iter().all(|f| f.available));
    assert!(diag.vision_available);
    assert!(diag.symbols_available);
    let img = platform
        .rasterize_symbol("battery.100", 14.0, 2)
        .expect("SF Symbol rasterizes");
    assert!(img.width > 0 && img.height > 0);
}

#[test]
fn system_and_battery_snapshots() {
    let platform = MacosPlatform::new();
    let sys = platform.system_snapshot();
    assert!(sys.cpu_count >= 1);
    let bat = platform.battery_snapshot();
    assert!(bat.source == "ac" || bat.source == "battery");
}

#[test]
fn apps_and_audio_snapshots() {
    let platform = MacosPlatform::new();
    let apps = platform.apps_snapshot();
    assert!(!apps.running.is_empty());
    let audio = platform.audio_snapshot();
    assert!(audio.devices.len() <= 256);
}

#[test]
fn session_focus_dock_wifi_and_permissions_snapshots() {
    let platform = MacosPlatform::new();
    let _session = platform.session_snapshot();
    let _focus = platform.focus_snapshot();
    let _dock = platform.dock_snapshot();
    let _wifi = platform.wifi_snapshot();
    let report = platform.permissions().check_all();
    assert_eq!(report.statuses.len(), 9);
}
