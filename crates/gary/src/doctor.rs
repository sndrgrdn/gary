//! Read-only `gary doctor` diagnostics: config, socket, and pure [`Platform`] feature probes.

use std::fs;
use std::path::Path;

use gary_caps::CapabilityRegistry;
use gary_config::{GaryPaths, Palette, ShellConfig, Theme};
use gary_types::Platform;
use serde_json::json;

/// Runs read-only diagnostics against `paths` and `platform`, returning `(all_ok, report_json)`.
///
/// Missing optional private OS features are reported as degraded warnings rather than failing exit status.
#[must_use]
pub fn run_doctor(
    paths: &GaryPaths,
    socket_path: &Path,
    platform: &dyn Platform,
) -> (bool, serde_json::Value) {
    let mut all_ok = true;

    let palette_res = match fs::read_to_string(paths.palette_config()) {
        Ok(raw) => Palette::parse_toml(&raw).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Palette::default()),
        Err(e) => Err(e.to_string()),
    };
    let palette_ok = palette_res.is_ok();
    all_ok &= palette_ok;

    let palette = palette_res.as_ref().cloned().unwrap_or_default();
    let theme_res = match fs::read_to_string(paths.theme_config()) {
        Ok(raw) => Theme::parse_json(&raw, &palette).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Theme::from_palette(&palette)),
        Err(e) => Err(e.to_string()),
    };
    let theme_ok = theme_res.is_ok();
    all_ok &= theme_ok;

    let shell_res = match fs::read_to_string(paths.shell_config()) {
        Ok(raw) => ShellConfig::parse_json(&raw).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ShellConfig::default()),
        Err(e) => Err(e.to_string()),
    };
    let shell_ok = shell_res.is_ok();
    all_ok &= shell_ok;

    let diag = platform.diagnostics();
    let available = diag.features.iter().filter(|f| f.available).count();
    let degraded: Vec<&str> = diag
        .features
        .iter()
        .filter(|f| !f.available)
        .map(|f| f.feature.as_str())
        .collect();
    let perm_report = platform.permissions().check_all();

    let report = json!({
        "ok": all_ok,
        "version": env!("CARGO_PKG_VERSION"),
        "capabilities": CapabilityRegistry::catalog().len(),
        "config": {
            "dir": paths.config_dir.display().to_string(),
            "paletteOk": palette_ok,
            "themeOk": theme_ok,
            "shellOk": shell_ok,
        },
        "socket": {
            "path": socket_path.display().to_string(),
            "exists": socket_path.exists(),
        },
        "platform": {
            "featuresAvailable": available,
            "featuresTotal": diag.features.len(),
            "degradedFeatures": degraded,
            "visionAvailable": diag.vision_available,
            "symbolsAvailable": diag.symbols_available,
            "displays": diag.display_count,
        },
        "permissions": {
            "allGranted": perm_report.all_granted(),
            "granted": perm_report.granted(),
            "missing": perm_report.missing(),
        },
    });
    (all_ok, report)
}
