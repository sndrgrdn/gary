//! Zero-drift headless plugin checker (`gary plugin check <dir>`).
//!
//! Validates `manifest.json`, scans for undeclared `@gary/*` imports, compiles all `.ts`/`.tsx`
//! sources via `rune-psychoscript`'s real Oxc + `.psbc` compiler, dry-boots every declared slot in
//! an isolated headless `PluginVm` + Rune `Runtime`, and optionally runs `tsgo`/`tsc --noEmit`
//! against an ephemeral `gary.d.ts` in a temporary directory without writing any files into the
//! plugin folder.

mod typecheck;
mod wasm;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gary_caps::CapabilityRegistry;
use gary_caps::api::{ModuleKind, find_module_spec};
use gary_config::{Palette, PluginManifest, Theme};
use gary_script::{
    HostBinder, HostBridge, PluginVm, PluginVmConfig, SymbolProvider, precompile_sources,
};
use gary_types::{CapabilityName, Platform, PluginKind, PluginOrigin, SlotKey};

use crate::bar_layout::{default_size_for_kind, symbol_resolver};
use crate::headless::{FrameOptions, HeadlessElement, HeadlessEngine, render_surface_headless};
use typecheck::{
    DryRunPlatform, TempDir, collect_script_files, resolve_png_output_path,
    run_ephemeral_typecheck, scan_gary_specifiers,
};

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

    let has_wasm = manifest
        .entry_points
        .values()
        .any(|e| PluginManifest::is_wasm_entry(e));
    let all_wasm = !manifest.entry_points.is_empty()
        && manifest
            .entry_points
            .values()
            .all(|e| PluginManifest::is_wasm_entry(e));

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

    let mut script_files: Vec<(String, String)> = Vec::new();
    if !all_wasm {
        collect_script_files(&abs_dir, &abs_dir, &mut script_files, &mut report.errors);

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
    }

    if !report.errors.is_empty() {
        return report;
    }

    // Headless compile + dry-boot + render every declared kind.
    let file_refs: Vec<(&str, &str)> = script_files
        .iter()
        .map(|(p, c)| (p.as_str(), c.as_str()))
        .collect();

    let platform: Arc<dyn Platform> = Arc::new(DryRunPlatform::new());
    let (sandbox, capabilities) = if all_wasm {
        (None, None)
    } else {
        let dir = TempDir::new("gary-plugin-check");
        let caps = Arc::new(CapabilityRegistry::new(Arc::clone(&platform), dir.path()));
        (Some(dir), Some(caps))
    };
    let theme = Theme::from_palette(&Palette::default());

    let total_ui_surfaces: usize = manifest
        .kinds
        .iter()
        .filter_map(|&k| {
            let entry = manifest.entry_points.get(&k)?;
            if k == PluginKind::Service {
                return None;
            }
            if PluginManifest::is_wasm_entry(entry) {
                Some(if k == PluginKind::BarWidget {
                    1
                } else {
                    manifest.surfaces.get(&k).map_or(1, BTreeSet::len)
                })
            } else {
                let extra = manifest
                    .surfaces
                    .get(&k)
                    .map_or(0, |s| s.iter().filter(|n| !n.is_main()).count());
                Some(1 + extra)
            }
        })
        .sum();

    let wasm_engine = if has_wasm {
        match gary_wasm::WasmEngine::new() {
            Ok(engine) => Some(engine),
            Err(err) => {
                report
                    .errors
                    .push(format!("failed to initialize Wasm engine: {err}"));
                return report;
            }
        }
    } else {
        None
    };
    let mut wasm_headless = has_wasm
        .then(|| HeadlessEngine::with_assets(opts.symbols.as_ref().map(symbol_resolver), None));

    for &kind in &manifest.kinds {
        let Some(entry) = manifest.entry_points.get(&kind) else {
            continue;
        };
        if PluginManifest::is_wasm_entry(entry) {
            if let (Some(engine), Some(headless)) = (&wasm_engine, wasm_headless.as_mut()) {
                let mut cx = wasm::WasmCheckCx {
                    abs_dir: &abs_dir,
                    manifest: &manifest,
                    platform: &platform,
                    theme: &theme,
                    opts,
                    total_ui_surfaces,
                    headless,
                    report: &mut report,
                };
                wasm::check_wasm_slot(engine, kind, entry, &mut cx);
            }
            continue;
        }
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
            capabilities: capabilities
                .as_ref()
                .map(|c| Arc::clone(c) as Arc<dyn gary_script::CapabilityBinder>),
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
            let viewport = opts
                .size
                .unwrap_or_else(|| default_size_for_kind(kind, 38.0));
            for surf in surfaces_to_render {
                let surface_name = surf.clone().unwrap_or_else(|| "main".to_owned());
                let label = if surface_name == "main" {
                    "render".to_owned()
                } else {
                    surface_name.clone()
                };
                let before_errs = vm.error_logs().len();
                let rendered = render_surface_headless(
                    Rc::clone(&vm),
                    &surface_name,
                    viewport,
                    FrameOptions {
                        scale: 2.0,
                        dark: true,
                        render_png: opts.png.is_some(),
                        collect_elements: opts.tree,
                    },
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
                        record_checked_surface(
                            &slot.to_string(),
                            kind,
                            surface_name,
                            frame,
                            total_ui_surfaces,
                            opts,
                            &mut report,
                        );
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

    if all_wasm {
        report.typecheck = "wasm".to_owned();
    } else if opts.typecheck {
        run_ephemeral_typecheck(&abs_dir, &all_declared_uses, &mut report);
    }

    report.ok = report.errors.is_empty();
    report
}

pub(super) fn record_checked_surface(
    slot: &str,
    kind: PluginKind,
    surface_name: String,
    frame: crate::headless::HeadlessFrame,
    total_ui_surfaces: usize,
    opts: &PluginCheckOptions,
    report: &mut PluginCheckReport,
) {
    for warn in &frame.overflow_warnings {
        report
            .warnings
            .push(format!("{slot}:{surface_name} {warn}"));
    }
    let mut png_path = None;
    if let (Some(base), Some(png_bytes)) = (&opts.png, &frame.png) {
        let dest = resolve_png_output_path(base, kind, &surface_name, total_ui_surfaces);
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
        slot: slot.to_owned(),
        surface: surface_name,
        size: [frame.logical_size.0, frame.logical_size.1],
        element_count: frame.element_count,
        elements: opts.tree.then_some(frame.elements),
        png_path,
        overflow_warnings: frame.overflow_warnings,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasm_manifest_rejects_missing_binary() {
        let dir = TempDir::new("gary-wasm-missing");
        fs::write(
            dir.path().join("manifest.json"),
            r#"{
                "schemaVersion": 2,
                "id": "user.missing-wasm",
                "kinds": ["bar-widget"],
                "entryPoints": { "bar-widget": "plugin.wasm" }
            }"#,
        )
        .expect("write manifest");

        let report = check_plugin_dir(dir.path(), &PluginCheckOptions::default());
        assert!(!report.ok);
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.contains("missing entry point") && e.contains("plugin.wasm")),
            "unexpected errors: {:?}",
            report.errors
        );
    }
}
