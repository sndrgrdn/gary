//! Native Rune UI inspection and automation IPC handlers (`Tree`, `Click`, `Hover`, `Scroll`,
//! `Key`, `Action`, `Capture`, `Frames`) for `ShellDriver`.

use std::fs;
use std::path::Path;

use crate::driver::ShellDriver;
use crate::headless::{HeadlessInteraction, SurfaceSnapshot};
use gary_core::Event;
use gary_protocol::{Request, Response};
use gary_types::{BarSection, Instant, PluginKind, SlotKey, SurfaceAddress, WallTime};

const CAPTURE_SCALE: f32 = 2.0;

fn is_bar_target(target: &SurfaceAddress) -> bool {
    matches!(target.plugin.as_str(), "builtin.bar" | "gary.bar")
}

/// Handles UI inspection and automation requests directly on [`ShellDriver`].
/// Returns `None` if `request` is not an inspection/automation verb.
pub(crate) fn try_handle(
    driver: &mut ShellDriver,
    now: Instant,
    wall: WallTime,
    request: &Request,
) -> Option<Response> {
    match request {
        Request::Tree { target } => Some(handle_tree(driver, target)),
        Request::Click { target, key } => {
            Some(handle_click_or_action(driver, target, "onClick", key))
        }
        Request::Hover { target, key } => Some(handle_hover(driver, target, key)),
        Request::Scroll { target, dx, dy } => Some(handle_scroll(driver, target, *dx, *dy)),
        Request::Key { target, key } => Some(handle_key(driver, now, wall, target, key)),
        Request::Action { target, name } => {
            Some(handle_click_or_action(driver, target, "onAction", name))
        }
        Request::Capture {
            target,
            output_path,
        } => Some(handle_capture(driver, target, output_path)),
        Request::Frames { seconds } => Some(handle_frames(driver, *seconds)),
        _ => None,
    }
}

fn handle_tree(driver: &mut ShellDriver, target: &SurfaceAddress) -> Response {
    if is_bar_target(target) {
        let display_count = driver.shell().surfaces().displays().len();
        let mut displays: Vec<serde_json::Value> = Vec::with_capacity(display_count);
        for idx in 0..display_count {
            let Some(d) = driver.shell().surfaces().displays().get(idx).cloned() else {
                continue;
            };
            let mut sections = serde_json::Map::new();
            for section in BarSection::ALL {
                let widgets: Vec<String> = driver
                    .shell()
                    .config()
                    .bar
                    .get(&section)
                    .map(|ids| ids.iter().map(|id| id.as_str().to_owned()).collect())
                    .unwrap_or_default();
                sections.insert(format!("{section:?}"), serde_json::json!(widgets));
            }
            let height = driver.bar_height_for(&d);
            let snap = driver.bar_snapshot(idx);
            let (elements, overflow_warnings) = snap
                .and_then(|s| {
                    driver
                        .headless
                        .render_bar(s, CAPTURE_SCALE, true, false, true)
                        .ok()
                })
                .map_or_else(
                    || (Vec::new(), Vec::new()),
                    |frame| {
                        (
                            frame.elements.iter().map(|e| e.to_json()).collect(),
                            frame.overflow_warnings,
                        )
                    },
                );
            displays.push(serde_json::json!({
                "display": d.id.as_str(),
                "frame": d.frame,
                "height": height,
                "notch": d.notch,
                "sections": sections,
                "elements": elements,
                "overflowWarnings": overflow_warnings,
            }));
        }
        return Response::ok_json(serde_json::json!({
            "target": target.to_string(),
            "kind": "bar",
            "height": driver.shell().theme().bar.height,
            "displays": displays,
        }));
    }

    let mounts: Vec<serde_json::Value> = driver
        .shell()
        .surfaces()
        .mounts()
        .iter()
        .filter(|(k, _)| k.slot.plugin == target.plugin && k.surface == target.surface)
        .map(|(k, state)| {
            serde_json::json!({
                "slot": format!("{}:{:?}", k.slot.plugin, k.slot.kind),
                "surface": k.surface.as_str(),
                "display": k.display.as_str(),
                "state": format!("{state:?}"),
            })
        })
        .collect();

    let (size, elements, overflow_warnings) = driver
        .resolve_surface_vm(&target.plugin, target.surface.as_str())
        .and_then(|(_, runtime, size)| {
            let snap = SurfaceSnapshot {
                runtime,
                surface: target.surface.as_str().to_owned(),
                tokens: driver.theme_tokens,
            };
            driver
                .headless
                .render_surface(snap, size, CAPTURE_SCALE, false, true)
                .ok()
                .map(|frame| {
                    (
                        Some([frame.logical_size.0, frame.logical_size.1]),
                        frame.elements.iter().map(|e| e.to_json()).collect(),
                        frame.overflow_warnings,
                    )
                })
        })
        .unwrap_or_else(|| (None, Vec::new(), Vec::new()));

    Response::ok_json(serde_json::json!({
        "target": target.to_string(),
        "kind": "surface",
        "mounts": mounts,
        "vmLoaded": driver.has_plugin_vm(&target.plugin),
        "size": size,
        "elements": elements,
        "overflowWarnings": overflow_warnings,
    }))
}

fn handle_click_or_action(
    driver: &mut ShellDriver,
    target: &SurfaceAddress,
    method: &str,
    query: &str,
) -> Response {
    if is_bar_target(target)
        && let Some(snap) = driver.bar_snapshot(0)
    {
        let outcome = driver
            .headless
            .interact_bar(snap, HeadlessInteraction::Click(query));
        let count = outcome.events.len();
        for (slot, ev) in outcome.events {
            driver.enqueue_wasm_ui_event(slot, ev);
        }
        return Response::ok_json(serde_json::json!({
            "target": target.to_string(),
            "method": method,
            "handled": count > 0,
            "events": count,
        }));
    }
    if let Some((slot, runtime, size)) =
        driver.resolve_surface_vm(&target.plugin, target.surface.as_str())
        && runtime.is_wasm()
    {
        let snap = SurfaceSnapshot {
            runtime,
            surface: target.surface.as_str().to_owned(),
            tokens: driver.theme_tokens,
        };
        let outcome =
            driver
                .headless
                .interact_surface(snap, size, HeadlessInteraction::Click(query));
        let count = outcome.events.len();
        for ev in outcome.events {
            driver.enqueue_wasm_ui_event(slot.clone(), ev);
        }
        return Response::ok_json(serde_json::json!({
            "target": target.to_string(),
            "method": method,
            "handled": count > 0,
            "events": count,
        }));
    }
    dispatch_surface_call(driver, target, method, &[serde_json::json!(query)])
}

fn handle_hover(driver: &mut ShellDriver, target: &SurfaceAddress, key: &str) -> Response {
    if is_bar_target(target)
        && let Some(snap) = driver.bar_snapshot(0)
    {
        let outcome = driver
            .headless
            .interact_bar(snap, HeadlessInteraction::Hover(key));
        return Response::ok_json(serde_json::json!({
            "target": target.to_string(),
            "method": "onHover",
            "handled": outcome.matched,
        }));
    }
    if let Some((_, runtime, size)) =
        driver.resolve_surface_vm(&target.plugin, target.surface.as_str())
        && runtime.is_wasm()
    {
        let snap = SurfaceSnapshot {
            runtime,
            surface: target.surface.as_str().to_owned(),
            tokens: driver.theme_tokens,
        };
        let outcome = driver
            .headless
            .interact_surface(snap, size, HeadlessInteraction::Hover(key));
        return Response::ok_json(serde_json::json!({
            "target": target.to_string(),
            "method": "onHover",
            "handled": outcome.matched,
        }));
    }
    dispatch_surface_call(driver, target, "onHover", &[serde_json::json!(key)])
}

fn handle_scroll(driver: &mut ShellDriver, target: &SurfaceAddress, dx: f64, dy: f64) -> Response {
    if is_bar_target(target)
        && let Some(snap) = driver.bar_snapshot(0)
    {
        let outcome = driver.headless.interact_bar(
            snap,
            HeadlessInteraction::Scroll {
                dx: dx as f32,
                dy: dy as f32,
            },
        );
        let count = outcome.events.len();
        for (slot, ev) in outcome.events {
            driver.enqueue_wasm_ui_event(slot, ev);
        }
        return Response::ok_json(serde_json::json!({
            "target": target.to_string(),
            "method": "onScroll",
            "handled": count > 0,
            "events": count,
        }));
    }
    if let Some((slot, runtime, size)) =
        driver.resolve_surface_vm(&target.plugin, target.surface.as_str())
        && runtime.is_wasm()
    {
        let snap = SurfaceSnapshot {
            runtime,
            surface: target.surface.as_str().to_owned(),
            tokens: driver.theme_tokens,
        };
        let outcome = driver.headless.interact_surface(
            snap,
            size,
            HeadlessInteraction::Scroll {
                dx: dx as f32,
                dy: dy as f32,
            },
        );
        let count = outcome.events.len();
        for ev in outcome.events {
            driver.enqueue_wasm_ui_event(slot.clone(), ev);
        }
        return Response::ok_json(serde_json::json!({
            "target": target.to_string(),
            "method": "onScroll",
            "handled": count > 0,
            "events": count,
        }));
    }
    dispatch_surface_call(
        driver,
        target,
        "onScroll",
        &[serde_json::json!({ "dx": dx, "dy": dy })],
    )
}

fn handle_key(
    driver: &mut ShellDriver,
    now: Instant,
    wall: WallTime,
    target: &SurfaceAddress,
    key: &str,
) -> Response {
    if let Some((_, runtime, _)) =
        driver.resolve_surface_vm(&target.plugin, target.surface.as_str())
        && runtime.is_wasm()
    {
        let handled = if key.eq_ignore_ascii_case("escape") && driver.is_surface_mounted(target) {
            driver.dispatch(now, wall, Event::ClickOutside);
            true
        } else {
            false
        };
        return Response::ok_json(serde_json::json!({
            "target": target.to_string(),
            "method": "onKey",
            "handled": handled,
        }));
    }
    dispatch_surface_call(driver, target, "onKey", &[serde_json::json!(key)])
}

fn dispatch_surface_call(
    driver: &ShellDriver,
    target: &SurfaceAddress,
    method: &str,
    args: &[serde_json::Value],
) -> Response {
    for kind in PluginKind::ALL {
        let slot = SlotKey::new(target.plugin.clone(), kind);
        if let Some(val) = driver.call_slot_json(&slot, method, args) {
            return Response::ok_json(serde_json::json!({
                "target": target.to_string(),
                "method": method,
                "handled": true,
                "result": val,
            }));
        }
    }
    Response::ok_json(serde_json::json!({
        "target": target.to_string(),
        "method": method,
        "handled": false,
    }))
}

fn handle_capture(
    driver: &mut ShellDriver,
    target: &SurfaceAddress,
    output_path: &str,
) -> Response {
    let path = Path::new(output_path);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Err(e) = fs::create_dir_all(parent)
    {
        return Response::err(format!("capture mkdir failed: {e}"));
    }

    if path.extension().and_then(|e| e.to_str()) == Some("json") {
        let tree = handle_tree(driver, target);
        let text = serde_json::to_string_pretty(&tree).unwrap_or_default();
        return match fs::write(path, text) {
            Ok(()) => Response::ok_json(serde_json::json!({
                "target": target.to_string(),
                "path": output_path,
                "format": "json",
            })),
            Err(e) => Response::err(format!("capture write failed: {e}")),
        };
    }

    let rendered = if is_bar_target(target) {
        let Some(snap) = driver.bar_snapshot(0) else {
            return Response::err("capture failed: no displays available");
        };
        driver
            .headless
            .render_bar(snap, CAPTURE_SCALE, true, true, false)
    } else {
        let Some((_, runtime, size)) =
            driver.resolve_surface_vm(&target.plugin, target.surface.as_str())
        else {
            return Response::err(format!("capture failed: no loaded VM for {target}"));
        };
        let snap = SurfaceSnapshot {
            runtime,
            surface: target.surface.as_str().to_owned(),
            tokens: driver.theme_tokens,
        };
        driver
            .headless
            .render_surface(snap, size, CAPTURE_SCALE, true, false)
    };

    let frame = match rendered {
        Ok(f) => f,
        Err(e) => return Response::err(format!("capture render failed: {e}")),
    };
    let Some(png) = frame.png else {
        return Response::err("capture render produced no PNG bytes");
    };

    match fs::write(path, &png) {
        Ok(()) => Response::ok_json(serde_json::json!({
            "target": target.to_string(),
            "path": output_path,
            "width": frame.pixel_size.0,
            "height": frame.pixel_size.1,
            "scale": frame.scale,
            "bytes": png.len(),
            "elements": frame.element_count,
            "overflowWarnings": frame.overflow_warnings,
        })),
        Err(e) => Response::err(format!("capture write failed: {e}")),
    }
}

fn handle_frames(driver: &mut ShellDriver, seconds: u32) -> Response {
    driver.refresh_overlay_metrics();
    let surfaces = driver.overlay_metrics();
    let total_presents: u64 = surfaces.iter().map(|s| s.presents).sum();
    let total_redraws: u64 = surfaces.iter().map(|s| s.redraws).sum();
    let presents_per_sec: u64 = surfaces.iter().map(|s| s.presents_per_sec).sum();
    Response::ok_json(serde_json::json!({
        "windowSeconds": seconds,
        "loadedVms": driver.loaded_vm_count(),
        "activeFeeds": driver.active_feed_count(),
        "mountedSurfaces": driver.shell().surfaces().mounts().len(),
        "displays": driver.shell().surfaces().displays().len(),
        "toasts": driver.toasts().len(),
        "totalRedraws": total_redraws,
        "totalPresents": total_presents,
        "presentsPerSec": presents_per_sec,
        "surfaces": surfaces
            .iter()
            .map(|s| {
                serde_json::json!({
                    "name": s.name,
                    "redraws": s.redraws,
                    "presents": s.presents,
                    "presentsPerSec": s.presents_per_sec,
                    "skipped": s.skipped,
                    "occluded": s.occluded,
                })
            })
            .collect::<Vec<_>>(),
    }))
}
