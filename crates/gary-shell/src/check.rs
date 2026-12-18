//! Zero-drift headless plugin checker (`gary plugin check <dir>`).
//!
//! Validates `manifest.json`, scans for undeclared `@gary/*` imports, compiles all `.ts`/`.tsx`
//! sources via `rune-psychoscript`'s real Oxc + `.psbc` compiler, dry-boots every declared slot in
//! an isolated headless `PluginVm` + Rune `Runtime`, and optionally runs `tsgo`/`tsc --noEmit`
//! against an ephemeral `gary.d.ts` in a temporary directory without writing any files into the
//! plugin folder.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_caps::CapabilityRegistry;
use gary_caps::api::{ModuleKind, emit_dts, find_module_spec};
use gary_config::manifest::SCRIPT_EXTENSIONS;
use gary_config::{Palette, PluginManifest, Theme};
use gary_script::{
    HostBinder, HostBridge, PluginVm, PluginVmConfig, SymbolProvider, precompile_sources,
};
use gary_types::{
    CapabilityName, DiagnosticsSnapshot, DisplayId, DisplayInfo, DockEdge, Permission,
    PermissionState, PermissionsPort, Platform, PluginKind, PluginOrigin, RasterImage, Rect,
    SlotKey, SurfaceLayer, SystemSnapshot,
};
use rune::{Cx, El, col};

use crate::headless::{HeadlessElement, render_headless};

static NEXT_CHECK_ID: AtomicU64 = AtomicU64::new(1);

/// Options controlling [`check_plugin_dir`].
#[derive(Clone)]
pub struct PluginCheckOptions {
    /// Run `tsgo` or `tsc --noEmit` against an ephemeral `gary.d.ts` when available on `PATH`.
    pub typecheck: bool,
    /// Include laid-out Rune element trees for each rendered slot/surface in the report.
    pub tree: bool,
    /// Optional PNG file or output directory for headless CPU-rasterized surface captures.
    pub png: Option<PathBuf>,
    /// Optional logical viewport size override `(width, height)` in points.
    pub size: Option<(f32, f32)>,
    /// Optional SF Symbol rasterizer (injected by the macOS CLI for live symbol fidelity in PNGs).
    pub symbols: Option<Arc<dyn SymbolProvider>>,
}

impl Default for PluginCheckOptions {
    fn default() -> Self {
        Self {
            typecheck: true,
            tree: false,
            png: None,
            size: None,
            symbols: None,
        }
    }
}

/// One UI slot/surface rendered headlessly during [`check_plugin_dir`].
#[derive(Debug, Clone)]
pub struct CheckedSurface {
    pub slot: String,
    pub surface: String,
    pub size: [f32; 2],
    pub element_count: usize,
    pub elements: Option<Vec<HeadlessElement>>,
    pub png_path: Option<String>,
    pub overflow_warnings: Vec<String>,
}

impl CheckedSurface {
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        let mut obj = serde_json::Map::new();
        obj.insert("slot".to_owned(), serde_json::json!(self.slot));
        obj.insert("surface".to_owned(), serde_json::json!(self.surface));
        obj.insert("size".to_owned(), serde_json::json!(self.size));
        obj.insert(
            "elementCount".to_owned(),
            serde_json::json!(self.element_count),
        );
        if let Some(ref png) = self.png_path {
            obj.insert("png".to_owned(), serde_json::json!(png));
        }
        if !self.overflow_warnings.is_empty() {
            obj.insert(
                "overflowWarnings".to_owned(),
                serde_json::json!(self.overflow_warnings),
            );
        }
        if let Some(ref elements) = self.elements {
            obj.insert(
                "elements".to_owned(),
                serde_json::json!(
                    elements
                        .iter()
                        .map(HeadlessElement::to_json)
                        .collect::<Vec<_>>()
                ),
            );
        }
        serde_json::Value::Object(obj)
    }
}

/// Structured report emitted by [`check_plugin_dir`].
#[derive(Debug, Clone)]
pub struct PluginCheckReport {
    pub ok: bool,
    pub plugin_id: Option<String>,
    pub dir: String,
    pub slots_checked: Vec<String>,
    pub surfaces: Vec<CheckedSurface>,
    pub typecheck: String,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl PluginCheckReport {
    /// Serializes this report as camelCase JSON for CLI output.
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        let mut obj = serde_json::Map::new();
        obj.insert("ok".to_owned(), serde_json::json!(self.ok));
        obj.insert("pluginId".to_owned(), serde_json::json!(self.plugin_id));
        obj.insert("dir".to_owned(), serde_json::json!(self.dir));
        obj.insert(
            "slotsChecked".to_owned(),
            serde_json::json!(self.slots_checked),
        );
        if !self.surfaces.is_empty() {
            obj.insert(
                "surfaces".to_owned(),
                serde_json::json!(
                    self.surfaces
                        .iter()
                        .map(CheckedSurface::to_json)
                        .collect::<Vec<_>>()
                ),
            );
        }
        obj.insert("typecheck".to_owned(), serde_json::json!(self.typecheck));
        obj.insert("errors".to_owned(), serde_json::json!(self.errors));
        obj.insert("warnings".to_owned(), serde_json::json!(self.warnings));
        serde_json::Value::Object(obj)
    }
}

struct DryRunPermissions;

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

struct DryRunPlatform {
    perms: DryRunPermissions,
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

struct DryApp {
    vm: Rc<PluginVm>,
    surface: Option<String>,
}

fn render_dry_app(app: &DryApp, cx: &mut Cx<DryApp>) -> El {
    let child = match &app.surface {
        Some(name) => app.vm.surface(cx, name),
        None => app.vm.view(cx),
    };
    col().w_full().h_full().child(child)
}

/// Validates a plugin directory end-to-end without mutating the plugin folder or live desktop.
#[must_use]
pub fn check_plugin_dir(dir: &Path, opts: &PluginCheckOptions) -> PluginCheckReport {
    let abs_dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut report = PluginCheckReport {
        ok: false,
        plugin_id: None,
        dir: abs_dir.display().to_string(),
        slots_checked: Vec::new(),
        surfaces: Vec::new(),
        typecheck: "skipped".to_owned(),
        errors: Vec::new(),
        warnings: Vec::new(),
    };

    let manifest_path = abs_dir.join("manifest.json");
    let raw_manifest = match fs::read_to_string(&manifest_path) {
        Ok(raw) => raw,
        Err(e) => {
            report
                .errors
                .push(format!("failed to read {}: {e}", manifest_path.display()));
            return report;
        }
    };

    let manifest = match PluginManifest::parse_json(&raw_manifest, PluginOrigin::User) {
        Ok(m) => m,
        Err(e) => {
            report.errors.push(format!("manifest.json: {e}"));
            return report;
        }
    };
    if let Err(inv) = manifest.check_invariants() {
        report
            .errors
            .push(format!("manifest.json invariant: {inv}"));
        return report;
    }
    report.plugin_id = Some(manifest.id.to_string());

    let mut script_files: Vec<(String, String)> = Vec::new();
    collect_script_files(&abs_dir, &abs_dir, &mut script_files, &mut report.errors);

    let all_declared_uses: BTreeSet<CapabilityName> = manifest
        .uses
        .values()
        .flat_map(|caps| caps.iter().copied())
        .collect();

    // Check every declared entry point exists on disk.
    for &kind in &manifest.kinds {
        if let Some(entry) = manifest.entry_points.get(&kind)
            && !abs_dir.join(entry).is_file()
        {
            report.errors.push(format!(
                "missing entry point \"{entry}\" declared for kind {kind}"
            ));
        }
    }

    // Static check for @gary/* module imports/requires (per-kind when file is a unique kind entry).
    for (rel, content) in &script_files {
        let entry_kinds: Vec<PluginKind> = manifest
            .entry_points
            .iter()
            .filter(|(_, entry)| entry.as_str() == rel.as_str())
            .map(|(&k, _)| k)
            .collect();
        let allowed_for_file: BTreeSet<CapabilityName> = if entry_kinds.is_empty() {
            all_declared_uses.clone()
        } else {
            entry_kinds
                .iter()
                .filter_map(|k| manifest.uses.get(k))
                .flatten()
                .copied()
                .collect()
        };
        for (line_no, spec) in scan_gary_specifiers(content) {
            match find_module_spec(&spec) {
                None => report.errors.push(format!(
                    "{rel}:{line_no}: unknown Gary module \"{spec}\" (run `gary plugin api` to list valid modules)"
                )),
                Some(info) => {
                    if let ModuleKind::Capability(cap) = info.kind
                        && !allowed_for_file.contains(&cap)
                    {
                        report.errors.push(format!(
                            "{rel}:{line_no}: imports \"{spec}\" but capability \"{}\" is not listed in manifest.uses",
                            cap.as_str()
                        ));
                    }
                }
            }
        }
    }

    if !report.errors.is_empty() {
        return report;
    }

    // Headless compile + dry-boot + render every declared kind.
    let file_refs: Vec<(&str, &str)> = script_files
        .iter()
        .map(|(p, c)| (p.as_str(), c.as_str()))
        .collect();

    let sandbox = TempDir::new("gary-plugin-check");

    let platform: Arc<dyn Platform> = Arc::new(DryRunPlatform {
        perms: DryRunPermissions,
    });
    let capabilities = Arc::new(CapabilityRegistry::new(platform, sandbox.path()));
    let theme = Theme::from_palette(&Palette::default());

    let total_ui_surfaces: usize = manifest
        .kinds
        .iter()
        .filter(|&&k| k != PluginKind::Service && manifest.entry_points.contains_key(&k))
        .map(|&k| {
            let extra = manifest
                .surfaces
                .get(&k)
                .map_or(0, |s| s.iter().filter(|n| !n.is_main()).count());
            1 + extra
        })
        .sum();

    for &kind in &manifest.kinds {
        let Some(entry) = manifest.entry_points.get(&kind) else {
            continue;
        };
        let slot = SlotKey::new(manifest.id.clone(), kind);
        let sources = match precompile_sources(entry, &file_refs) {
            Ok(s) => s,
            Err(e) => {
                report
                    .errors
                    .push(format!("{slot} compile failed ({entry}): {e}"));
                continue;
            }
        };

        let bridge = HostBridge::new(&theme, manifest.default_settings.clone());
        let binder = HostBinder {
            slot: slot.clone(),
            allowed_uses: manifest.uses.get(&kind).cloned().unwrap_or_default(),
            subscribed_topics: manifest.subscribes.get(&kind).cloned().unwrap_or_default(),
            bridge,
            capabilities: Some(Arc::clone(&capabilities) as Arc<dyn gary_script::CapabilityBinder>),
        };

        let vm = Rc::new(PluginVm::start(
            slot.clone(),
            sources,
            binder,
            opts.symbols.clone(),
            PluginVmConfig::default(),
        ));
        if let Some(err) = vm.error() {
            report.errors.push(format!("{slot} boot failed: {err}"));
            continue;
        }

        if kind != PluginKind::Service {
            let mut surfaces_to_render: Vec<Option<String>> = vec![None];
            if let Some(declared) = manifest.surfaces.get(&kind) {
                for s in declared {
                    if !s.is_main() {
                        surfaces_to_render.push(Some(s.as_str().to_owned()));
                    }
                }
            }
            let viewport = opts.size.unwrap_or(match kind {
                PluginKind::BarWidget => (320.0, 38.0),
                PluginKind::Bar => (1512.0, 38.0),
                PluginKind::Panel
                | PluginKind::Overlay
                | PluginKind::Menu
                | PluginKind::Service => (520.0, 420.0),
            });
            for surf in surfaces_to_render {
                let surface_name = surf.clone().unwrap_or_else(|| "main".to_owned());
                let label = if surface_name == "main" {
                    "render".to_owned()
                } else {
                    surface_name.clone()
                };
                let before_errs = vm.error_logs().len();
                let rendered = render_headless(
                    DryApp {
                        vm: Rc::clone(&vm),
                        surface: surf,
                    },
                    render_dry_app,
                    viewport,
                    2.0,
                    true,
                    opts.png.is_some(),
                );
                if let Some(err) = vm.error() {
                    report
                        .errors
                        .push(format!("{slot} {label}() failed: {err}"));
                    continue;
                }
                let new_errs: Vec<String> = vm.error_logs().into_iter().skip(before_errs).collect();
                if !new_errs.is_empty() {
                    for msg in new_errs {
                        report
                            .errors
                            .push(format!("{slot} {label}() failed: {msg}"));
                    }
                    continue;
                }
                match rendered {
                    Ok(frame) => {
                        for warn in &frame.overflow_warnings {
                            report
                                .warnings
                                .push(format!("{slot}:{surface_name} {warn}"));
                        }
                        let mut png_path = None;
                        if let (Some(base), Some(png_bytes)) = (&opts.png, &frame.png) {
                            let dest = resolve_png_output_path(
                                base,
                                kind,
                                &surface_name,
                                total_ui_surfaces,
                            );
                            if let Some(parent) = dest.parent()
                                && !parent.as_os_str().is_empty()
                                && let Err(e) = fs::create_dir_all(parent)
                            {
                                report
                                    .errors
                                    .push(format!("failed to create {}: {e}", parent.display()));
                            } else if let Err(e) = fs::write(&dest, png_bytes) {
                                report
                                    .errors
                                    .push(format!("failed to write {}: {e}", dest.display()));
                            } else {
                                png_path = Some(dest.display().to_string());
                            }
                        }
                        report.surfaces.push(CheckedSurface {
                            slot: slot.to_string(),
                            surface: surface_name,
                            size: [frame.logical_size.0, frame.logical_size.1],
                            element_count: frame.elements.len(),
                            elements: opts.tree.then_some(frame.elements),
                            png_path,
                            overflow_warnings: frame.overflow_warnings,
                        });
                    }
                    Err(e) => {
                        report
                            .errors
                            .push(format!("{slot} {label}() headless render failed: {e}"));
                    }
                }
            }
        }

        report.slots_checked.push(slot.to_string());
    }

    drop(sandbox);

    // Optional ephemeral TypeScript check (writes only to a temp dir, never into the plugin dir).
    if opts.typecheck {
        run_ephemeral_typecheck(&abs_dir, &all_declared_uses, &mut report);
    }

    report.ok = report.errors.is_empty();
    report
}

fn collect_script_files(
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

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = NEXT_CHECK_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()));
        drop(fs::create_dir_all(&path));
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

fn scan_gary_specifiers(source: &str) -> Vec<(usize, String)> {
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

fn run_ephemeral_typecheck(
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

fn resolve_png_output_path(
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
