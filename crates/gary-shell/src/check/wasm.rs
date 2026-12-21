//! Headless validation and Rune layout/PNG rendering for `.wasm` Component plugin entries.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use gary_config::{PluginManifest, Theme};
use gary_types::{CapabilityName, Platform, PluginKind, SlotKey};
use gary_ui::ThemeTokens;
use gary_wasm::{
    ClockSnapshot, MediaKey, MediaKeyEvent, Modifiers, SurfaceEvent, SymbolResolver, ValidatedTree,
    WasmEngine, WasmPluginSlot, render_tree_to_el_with_symbols,
};
use rune::{Cx, El, col, text};

use crate::bar_layout::default_size_for_kind;
use crate::check::{CheckedSurface, PluginCheckOptions, PluginCheckReport, record_checked_surface};
use crate::headless::render_headless;

pub(super) struct WasmCheckCx<'a> {
    pub abs_dir: &'a Path,
    pub manifest: &'a PluginManifest,
    pub platform: &'a Arc<dyn Platform>,
    pub theme: &'a Theme,
    pub opts: &'a PluginCheckOptions,
    pub total_ui_surfaces: usize,
    pub report: &'a mut PluginCheckReport,
}

struct WasmPreviewState {
    tree: ValidatedTree,
    theme: Theme,
    symbols: Option<SymbolResolver>,
}

fn wasm_preview_view(state: &WasmPreviewState, _cx: &mut Cx<WasmPreviewState>) -> El {
    let tokens = ThemeTokens::from_theme(&state.theme);
    let body =
        match render_tree_to_el_with_symbols(&tokens, &state.tree, None, state.symbols.as_ref()) {
            Ok(elem) => elem,
            Err(err) => text(err.to_string()).color(tokens.bad),
        };
    col().w_full().h_full().center().child(body)
}

fn deterministic_clock() -> ClockSnapshot {
    ClockSnapshot {
        unix: 1_700_000_000,
        hour: 9,
        minute: 41,
        second: 0,
        text: "09:41".to_owned(),
        formatted: "09:41".to_owned(),
    }
}

fn render_or_record_error(
    slot: &mut WasmPluginSlot,
    slot_key: &SlotKey,
    surface_name: &str,
    errors: &mut Vec<String>,
) -> Option<Option<ValidatedTree>> {
    match slot.render(surface_name) {
        Ok(t) => Some(t),
        Err(err) => {
            errors.push(format!("{slot_key} render({surface_name}) failed: {err}"));
            None
        }
    }
}

pub(super) fn check_wasm_slot(
    engine: &WasmEngine,
    kind: PluginKind,
    entry: &str,
    cx: &mut WasmCheckCx<'_>,
) {
    let slot_key = SlotKey::new(cx.manifest.id.clone(), kind);
    let allowed_uses: BTreeSet<CapabilityName> =
        cx.manifest.uses.get(&kind).cloned().unwrap_or_default();
    let wasm_path = cx.abs_dir.join(entry);
    let mut slot = match WasmPluginSlot::load_file(
        engine,
        &wasm_path,
        slot_key.to_string(),
        Arc::clone(cx.platform),
        allowed_uses,
    ) {
        Ok(s) => s,
        Err(err) => {
            cx.report
                .errors
                .push(format!("{slot_key} wasm boot failed ({entry}): {err}"));
            return;
        }
    };

    if let Err(err) = slot.seed_platform_topics(Some(deterministic_clock())) {
        cx.report
            .errors
            .push(format!("{slot_key} topic seed failed: {err}"));
        return;
    }

    if kind != PluginKind::Service {
        let mut surfaces_to_render: Vec<String> = Vec::new();
        if kind == PluginKind::BarWidget {
            surfaces_to_render.push("bar".to_owned());
        } else if let Some(declared) = cx.manifest.surfaces.get(&kind) {
            for s in declared {
                surfaces_to_render.push(s.as_str().to_owned());
            }
        } else {
            surfaces_to_render.push("main".to_owned());
        }

        let viewport = cx
            .opts
            .size
            .unwrap_or_else(|| default_size_for_kind(kind, 38.0));

        for surface_name in surfaces_to_render {
            let before_errs = slot.error_logs().len();
            if kind.is_surface()
                && let Err(err) = slot.on_surface(&SurfaceEvent::Opened(surface_name.clone()))
            {
                cx.report.errors.push(format!(
                    "{slot_key} on_surface({surface_name}) failed: {err}"
                ));
                continue;
            }
            let Some(mut rendered_tree) =
                render_or_record_error(&mut slot, &slot_key, &surface_name, &mut cx.report.errors)
            else {
                continue;
            };
            if rendered_tree.is_none() && surface_name == "osd" {
                if let Err(err) = slot.on_media_key(MediaKeyEvent {
                    key: MediaKey::VolumeUp,
                    down: true,
                    modifiers: Modifiers::empty(),
                }) {
                    cx.report.errors.push(format!(
                        "{slot_key} on_media_key({surface_name}) failed: {err}"
                    ));
                    continue;
                }
                let Some(retried) = render_or_record_error(
                    &mut slot,
                    &slot_key,
                    &surface_name,
                    &mut cx.report.errors,
                ) else {
                    continue;
                };
                rendered_tree = retried;
            }
            let new_errs: Vec<&str> = slot.error_logs().into_iter().skip(before_errs).collect();
            if !new_errs.is_empty() {
                for msg in new_errs {
                    cx.report
                        .errors
                        .push(format!("{slot_key} {surface_name} error: {msg}"));
                }
                continue;
            }
            let Some(tree) = rendered_tree else {
                cx.report.surfaces.push(CheckedSurface {
                    slot: slot_key.to_string(),
                    surface: surface_name,
                    size: [viewport.0, viewport.1],
                    element_count: 0,
                    elements: None,
                    png_path: None,
                    overflow_warnings: Vec::new(),
                });
                continue;
            };
            let state = WasmPreviewState {
                tree,
                theme: cx.theme.clone(),
                symbols: cx
                    .opts
                    .symbols
                    .as_ref()
                    .map(crate::bar_layout::symbol_resolver),
            };
            match render_headless(
                state,
                wasm_preview_view,
                viewport,
                2.0,
                true,
                cx.opts.png.is_some(),
            ) {
                Ok(frame) => {
                    record_checked_surface(
                        &slot_key.to_string(),
                        kind,
                        surface_name,
                        frame,
                        cx.total_ui_surfaces,
                        cx.opts,
                        cx.report,
                    );
                }
                Err(err) => {
                    cx.report.errors.push(format!(
                        "{slot_key} {surface_name} headless render failed: {err}"
                    ));
                }
            }
        }
    }

    if let Err(inv) = slot.check_invariants() {
        cx.report
            .errors
            .push(format!("{slot_key} invariant failed: {inv}"));
    }

    cx.report.slots_checked.push(slot_key.to_string());
}
