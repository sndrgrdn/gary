//! Headless validation and Rune layout/PNG rendering for `.wasm` Component plugin entries.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use gary_config::{PluginManifest, Theme};
use gary_types::topic_payload::ClockSnapshot;
use gary_types::{CapabilityName, MediaKey, Modifiers, Platform, PluginKind, SlotKey, Topic};
use gary_ui::ThemeTokens;
use gary_wasm::{ValidatedTree, WasmEngine, WasmPluginSlot};

use crate::bar_layout::default_size_for_kind;
use crate::check::{CheckedSurface, PluginCheckOptions, PluginCheckReport, record_checked_surface};
use crate::headless::HeadlessEngine;

pub(super) struct WasmCheckCx<'a> {
    pub abs_dir: &'a Path,
    pub manifest: &'a PluginManifest,
    pub platform: &'a Arc<dyn Platform>,
    pub theme: &'a Theme,
    pub opts: &'a PluginCheckOptions,
    pub total_ui_surfaces: usize,
    pub headless: &'a mut HeadlessEngine,
    pub report: &'a mut PluginCheckReport,
}

fn deterministic_clock() -> ClockSnapshot {
    ClockSnapshot {
        unix: 1_700_000_000,
        hour: 9,
        minute: 41,
        second: 0,
        text: Arc::from("09:41"),
        formatted: Arc::from("09:41"),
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

fn record_new_error_logs(
    slot: &WasmPluginSlot,
    before: usize,
    context: &str,
    slot_key: &SlotKey,
    errors: &mut Vec<String>,
) -> bool {
    let new_errs: Vec<&str> = slot.error_logs().into_iter().skip(before).collect();
    if new_errs.is_empty() {
        return false;
    }
    for msg in new_errs {
        errors.push(format!("{slot_key} {context} error: {msg}"));
    }
    true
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
    let subscribed_topics: BTreeSet<Topic> = cx
        .manifest
        .subscribes
        .get(&kind)
        .cloned()
        .unwrap_or_default();
    let wasm_path = cx.abs_dir.join(entry);
    let mut slot = match WasmPluginSlot::load_file(
        engine,
        &wasm_path,
        slot_key.to_string(),
        Arc::clone(cx.platform),
        allowed_uses,
        subscribed_topics,
    ) {
        Ok(s) => s,
        Err(err) => {
            cx.report
                .errors
                .push(format!("{slot_key} wasm boot failed ({entry}): {err}"));
            return;
        }
    };

    let before_seed_errs = slot.error_logs().len();
    let clock = deterministic_clock();
    if let Err(err) = slot.seed_platform_topics(Some(&clock)) {
        cx.report
            .errors
            .push(format!("{slot_key} topic seed failed: {err}"));
        return;
    }
    record_new_error_logs(
        &slot,
        before_seed_errs,
        "topic seed",
        &slot_key,
        &mut cx.report.errors,
    );

    let tokens = ThemeTokens::from_theme(cx.theme);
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
                && let Err(err) = slot.on_surface_opened(&surface_name)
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
                if let Err(err) = slot.on_media_key(MediaKey::VolumeUp, true, Modifiers::NONE) {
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
            if record_new_error_logs(
                &slot,
                before_errs,
                &surface_name,
                &slot_key,
                &mut cx.report.errors,
            ) {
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
            match cx.headless.render_wasm_tree(
                tree,
                tokens,
                viewport,
                2.0,
                true,
                cx.opts.png.is_some(),
                cx.opts.tree,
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

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use std::path::PathBuf;

    use gary_types::PluginId;
    use gary_types::platform::fake::FakePlatform;

    use super::*;

    #[test]
    fn record_new_error_logs_captures_guest_log_error_records() {
        let probe =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/wasm-probe/probe.wasm");
        assert!(probe.is_file(), "probe.wasm must exist");
        let engine = WasmEngine::new().expect("wasm engine");
        let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
        let slot_key = SlotKey::new(PluginId::parse("user.err").expect("pid"), PluginKind::Menu);
        let mut slot = WasmPluginSlot::load_file(
            &engine,
            &probe,
            slot_key.to_string(),
            platform,
            BTreeSet::new(),
            BTreeSet::new(),
        )
        .expect("load probe");
        let _ = slot.render("main").expect("render main");

        let mut errors = Vec::new();
        assert!(!record_new_error_logs(
            &slot,
            0,
            "topic seed",
            &slot_key,
            &mut errors
        ));

        // Probe's "Surface & Timer" list row action emits `log::error("probe: surface-timer")`.
        // ActionIds are scoped per surface (`(surface_index << 16) | local_id`), so scan the first
        // surface slot's range to hit the action deterministically.
        for local_id in 1..=32u32 {
            let action_id = (1u32 << 16) | local_id;
            slot.on_ui_event(gary_wasm::UiEvent::Press(action_id))
                .expect("press event");
        }
        assert!(
            record_new_error_logs(&slot, 0, "main", &slot_key, &mut errors),
            "expected guest log::error to be captured"
        );
        assert!(
            errors.iter().any(|e| e.contains("probe: surface-timer")),
            "expected probe: surface-timer error, got: {errors:?}"
        );
    }
}
