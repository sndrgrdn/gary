//! Native Rune UI inspection and automation IPC handlers (`Tree`, `Click`, `Hover`, `Scroll`,
//! `Key`, `Action`, `Capture`, `Frames`) for `ShellDriver`.

use std::fs;
use std::path::Path;
use std::rc::Rc;

use gary_protocol::{Request, Response};
use gary_script::PluginVm;
use gary_types::{BarSection, PluginKind, SlotKey, SurfaceAddress};
use rune::{Cx, El, col};

use crate::bar_layout::BarSnapshot;
use crate::driver::ShellDriver;
use crate::headless::render_headless;

const CAPTURE_SCALE: f32 = 2.0;

struct SurfaceSnapshot {
    vm: Rc<PluginVm>,
    surface: String,
}

fn render_bar_snapshot(bar: &BarSnapshot, cx: &mut Cx<BarSnapshot>) -> El {
    bar.render(cx)
}

fn render_surface_snapshot(surf: &SurfaceSnapshot, cx: &mut Cx<SurfaceSnapshot>) -> El {
    let child = if surf.surface == "main" {
        surf.vm.view(cx)
    } else {
        surf.vm.surface(cx, &surf.surface)
    };
    col().w_full().h_full().child(child)
}

fn is_bar_target(target: &SurfaceAddress) -> bool {
    matches!(target.plugin.as_str(), "builtin.bar" | "gary.bar")
}

/// Handles UI inspection and automation requests directly on [`ShellDriver`].
/// Returns `None` if `request` is not an inspection/automation verb.
pub(crate) fn try_handle(driver: &mut ShellDriver, request: &Request) -> Option<Response> {
    match request {
        Request::Tree { target } => Some(handle_tree(driver, target)),
        Request::Click { target, key } => Some(dispatch_surface_call(
            driver,
            target,
            "onClick",
            &[serde_json::json!(key)],
        )),
        Request::Hover { target, key } => Some(dispatch_surface_call(
            driver,
            target,
            "onHover",
            &[serde_json::json!(key)],
        )),
        Request::Scroll { target, dx, dy } => Some(dispatch_surface_call(
            driver,
            target,
            "onScroll",
            &[serde_json::json!({ "dx": dx, "dy": dy })],
        )),
        Request::Key { target, key } => Some(dispatch_surface_call(
            driver,
            target,
            "onKey",
            &[serde_json::json!(key)],
        )),
        Request::Action { target, name } => Some(dispatch_surface_call(
            driver,
            target,
            "onAction",
            &[serde_json::json!(name)],
        )),
        Request::Capture {
            target,
            output_path,
        } => Some(handle_capture(driver, target, output_path)),
        Request::Frames { seconds } => Some(handle_frames(driver, *seconds)),
        _ => None,
    }
}

fn handle_tree(driver: &ShellDriver, target: &SurfaceAddress) -> Response {
    if is_bar_target(target) {
        let displays: Vec<serde_json::Value> = driver
            .shell()
            .surfaces()
            .displays()
            .iter()
            .enumerate()
            .map(|(idx, d)| {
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
                let size = (
                    (d.frame.size.width as f32).max(1.0),
                    driver.bar_height_for(d),
                );
                let (elements, overflow_warnings) = driver
                    .bar_snapshot(idx)
                    .and_then(|snap| {
                        render_headless(snap, render_bar_snapshot, size, CAPTURE_SCALE, true, false)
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
                serde_json::json!({
                    "display": d.id.as_str(),
                    "frame": d.frame,
                    "height": size.1,
                    "notch": d.notch,
                    "sections": sections,
                    "elements": elements,
                    "overflowWarnings": overflow_warnings,
                })
            })
            .collect();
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
        .and_then(|(_, vm, size)| {
            let snap = SurfaceSnapshot {
                vm,
                surface: target.surface.as_str().to_owned(),
            };
            render_headless(
                snap,
                render_surface_snapshot,
                size,
                CAPTURE_SCALE,
                true,
                false,
            )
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

fn handle_capture(driver: &ShellDriver, target: &SurfaceAddress, output_path: &str) -> Response {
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
        let size = ((snap.display.frame.size.width as f32).max(1.0), snap.height);
        render_headless(snap, render_bar_snapshot, size, CAPTURE_SCALE, true, true)
    } else {
        let Some((_, vm, size)) =
            driver.resolve_surface_vm(&target.plugin, target.surface.as_str())
        else {
            return Response::err(format!("capture failed: no loaded VM for {target}"));
        };
        let snap = SurfaceSnapshot {
            vm,
            surface: target.surface.as_str().to_owned(),
        };
        render_headless(
            snap,
            render_surface_snapshot,
            size,
            CAPTURE_SCALE,
            true,
            true,
        )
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
            "elements": frame.elements.len(),
            "overflowWarnings": frame.overflow_warnings,
        })),
        Err(e) => Response::err(format!("capture write failed: {e}")),
    }
}

fn handle_frames(driver: &ShellDriver, seconds: u32) -> Response {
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
