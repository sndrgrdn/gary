#![forbid(unsafe_code)]

use gary_macos::MacosPlatform;
use gary_types::{MediaKey, Platform, SurfaceLayer};

#[test]
fn macos_platform_mapper_probes_cleanly_without_mutating_host() {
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

    let sys = platform.system_snapshot();
    assert!(sys.cpu_count >= 1);

    let report = platform.permissions().check_all();
    assert_eq!(report.statuses.len(), 9);
}
