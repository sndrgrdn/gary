//! Dry-run platform, source scanning, temp directory, PNG path resolution, and ephemeral
//! `tsgo`/`tsc` typechecking helpers for [`super::check_plugin_dir`].

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_caps::api::emit_dts;
use gary_config::manifest::SCRIPT_EXTENSIONS;
use gary_types::{
    CapabilityName, DiagnosticsSnapshot, DisplayId, DisplayInfo, DockEdge, Permission,
    PermissionState, PermissionsPort, Platform, PluginKind, RasterImage, Rect, SurfaceLayer,
    SystemSnapshot,
};

use super::PluginCheckReport;

static NEXT_CHECK_ID: AtomicU64 = AtomicU64::new(1);

/// Temporary directory removed automatically on drop.
pub(super) struct TempDir(PathBuf);

impl TempDir {
    pub(super) fn new(prefix: &str) -> Self {
        let id = NEXT_CHECK_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()));
        drop(fs::create_dir_all(&path));
        Self(path)
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

pub(super) struct DryRunPermissions;

impl PermissionsPort for DryRunPermissions {
    fn check(&self, _permission: Permission) -> PermissionState {
        PermissionState::NotDetermined
    }

    fn request(&self, _permission: Permission) -> PermissionState {
        PermissionState::NotDetermined
    }

    fn open_settings(&self, _permission: Option<Permission>) -> bool {
        false
    }
}

pub(super) struct DryRunPlatform {
    perms: DryRunPermissions,
}

impl DryRunPlatform {
    pub(super) fn new() -> Self {
        Self {
            perms: DryRunPermissions,
        }
    }
}

impl Platform for DryRunPlatform {
    fn permissions(&self) -> &dyn PermissionsPort {
        &self.perms
    }

    fn window_level(&self, layer: SurfaceLayer) -> isize {
        match layer {
            SurfaceLayer::Desktop => -20,
            SurfaceLayer::Below => -1,
            SurfaceLayer::Normal => 0,
            SurfaceLayer::Top => 3,
            SurfaceLayer::Overlay => 101,
            SurfaceLayer::Notch => 25,
        }
    }

    fn snapshot_displays(&self) -> Vec<DisplayInfo> {
        DisplayId::parse("display-0")
            .ok()
            .into_iter()
            .map(|id| DisplayInfo {
                id,
                index: 0,
                frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
                band: 38.0,
                notch: None,
                refresh_rate: 120,
            })
            .collect()
    }

    fn read_clipboard_text(&self) -> Option<String> {
        None
    }

    fn write_clipboard_text(&self, _text: &str) -> bool {
        false
    }

    fn get_brightness(&self, _display: Option<&DisplayId>) -> Option<f32> {
        Some(0.75)
    }

    fn set_brightness(&self, _display: Option<&DisplayId>, _level: f32) -> bool {
        false
    }

    fn set_menubar_hidden(&self, _hidden: bool) -> bool {
        false
    }

    fn get_dock_autohide(&self) -> Option<bool> {
        Some(false)
    }

    fn set_dock_autohide(&self, _enabled: bool) -> bool {
        false
    }

    fn set_dock_reserve(&self, _reserve: Option<(DockEdge, f64)>) -> bool {
        false
    }

    fn rasterize_symbol(
        &self,
        _name: &str,
        _point_size: f64,
        _scale: usize,
    ) -> Option<RasterImage> {
        None
    }

    fn system_snapshot(&self) -> SystemSnapshot {
        SystemSnapshot {
            load_1m: 0.0,
            load_5m: 0.0,
            load_15m: 0.0,
            cpu_count: 1,
        }
    }

    fn diagnostics(&self) -> DiagnosticsSnapshot {
        DiagnosticsSnapshot {
            features: Vec::new(),
            vision_available: false,
            symbols_available: false,
            display_count: 1,
        }
    }
}

pub(super) fn collect_script_files(
    root: &Path,
    cur: &Path,
    out: &mut Vec<(String, String)>,
    errors: &mut Vec<String>,
) {
    let Ok(rd) = fs::read_dir(cur) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        if path.is_dir() {
            collect_script_files(root, &path, out, errors);
        } else if path.is_file()
            && !name.ends_with(".d.ts")
            && SCRIPT_EXTENSIONS.iter().any(|ext| name.ends_with(ext))
        {
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            match fs::read_to_string(&path) {
                Ok(text) => out.push((rel_str, text)),
                Err(e) => errors.push(format!("failed to read {rel_str}: {e}")),
            }
        }
    }
}

pub(super) fn scan_gary_specifiers(source: &str) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.starts_with('*') {
            continue;
        }
        let bytes = line.as_bytes();
        let mut i = 0usize;
        while i + 6 < bytes.len() {
            let q = bytes[i];
            if (q == b'"' || q == b'\'')
                && line[i + 1..].starts_with("@gary/")
                && let Some(end_rel) = line[i + 1..].find(q as char)
            {
                let before = line[..i].trim_end();
                let is_module_load = before.ends_with("from")
                    || before.ends_with("import")
                    || before.ends_with("require(")
                    || before.ends_with("import(");
                let spec = &line[i + 1..i + 1 + end_rel];
                if is_module_load
                    && spec.len() > 6
                    && spec
                        .bytes()
                        .skip(6)
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    found.push((idx + 1, spec.to_owned()));
                }
                i += end_rel + 2;
                continue;
            }
            i += 1;
        }
    }
    found
}

pub(super) fn run_ephemeral_typecheck(
    abs_dir: &Path,
    allowed_uses: &BTreeSet<CapabilityName>,
    report: &mut PluginCheckReport,
) {
    let checker = ["tsgo", "tsc"].into_iter().find(|bin| {
        Command::new(bin)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    });
    let Some(bin) = checker else {
        report.typecheck = "skipped (tsgo/tsc not found on PATH)".to_owned();
        return;
    };

    let tmp = TempDir::new("gary-tsc");
    let dts_path = tmp.path().join("gary.d.ts");
    let tsconfig_path = tmp.path().join("tsconfig.json");
    let dts = emit_dts(Some(allowed_uses));
    let dir_str = abs_dir.display().to_string();
    let tsconfig = serde_json::json!({
        "compilerOptions": {
            "target": "ES2022",
            "module": "ESNext",
            "moduleResolution": "Bundler",
            "jsx": "preserve",
            "noEmit": true,
            "skipLibCheck": true,
            "allowJs": true,
            "strict": false,
            "noImplicitAny": false
        },
        "include": [
            format!("{dir_str}/**/*.ts"),
            format!("{dir_str}/**/*.tsx"),
            "./gary.d.ts"
        ]
    });

    if fs::write(&dts_path, dts).is_ok()
        && fs::write(
            &tsconfig_path,
            serde_json::to_string_pretty(&tsconfig).unwrap_or_default(),
        )
        .is_ok()
    {
        match Command::new(bin)
            .args(["--noEmit", "-p"])
            .arg(&tsconfig_path)
            .output()
        {
            Ok(out) if out.status.success() => {
                report.typecheck = format!("passed ({bin})");
            }
            Ok(out) => {
                report.typecheck = format!("failed ({bin})");
                let combined = format!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                for line in combined.lines().filter(|l| !l.trim().is_empty()) {
                    report.errors.push(format!("{bin}: {line}"));
                }
            }
            Err(e) => {
                report.warnings.push(format!("failed to invoke {bin}: {e}"));
            }
        }
    }
}

pub(super) fn resolve_png_output_path(
    base: &Path,
    kind: PluginKind,
    surface: &str,
    total_ui_surfaces: usize,
) -> PathBuf {
    let is_png_file = base
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("png"));
    if is_png_file {
        if total_ui_surfaces <= 1 {
            base.to_path_buf()
        } else {
            let stem = base
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("capture");
            let file_name = format!("{stem}-{kind}-{surface}.png");
            base.with_file_name(file_name)
        }
    } else {
        base.join(format!("{kind}-{surface}.png"))
    }
}
