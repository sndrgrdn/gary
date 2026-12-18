//! Read-only `gary doctor` diagnostics: private SPI probe, Vision, SF Symbols, config & socket check.

use std::fs;
use std::path::Path;

use gary_caps::CapabilityRegistry;
use gary_config::{GaryPaths, Palette, ShellConfig, Theme};
use serde_json::json;

/// Runs read-only diagnostics against `paths` and returns `(all_ok, report_json)`.
#[must_use]
pub fn run_doctor(paths: &GaryPaths, socket_path: &Path) -> (bool, serde_json::Value) {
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

    #[cfg(target_os = "macos")]
    let (spi_resolved, spi_total, vision_ok, sf_ok, displays_count) = {
        let syms = gary_macos::spi::probe_private_symbols();
        let resolved = syms.iter().filter(|s| s.resolved).count();
        let vision = gary_macos::vision::vision_requests_available();
        let sf = gary_macos::symbols::rasterize_sf_symbol("battery.100", 14.0, 2).is_some();
        let displays = gary_macos::display::snapshot_displays().len();
        (resolved, syms.len(), vision, sf, displays)
    };
    #[cfg(not(target_os = "macos"))]
    let (spi_resolved, spi_total, vision_ok, sf_ok, displays_count) =
        (0usize, 0usize, false, false, 0usize);

    if spi_total > 0 && spi_resolved != spi_total {
        all_ok = false;
    }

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
        "macos": {
            "privateSymbolsResolved": spi_resolved,
            "privateSymbolsTotal": spi_total,
            "visionAvailable": vision_ok,
            "sfSymbolsAvailable": sf_ok,
            "displays": displays_count,
        },
    });
    (all_ok, report)
}
