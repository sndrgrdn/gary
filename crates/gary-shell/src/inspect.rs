//! UI inspection and automation IPC handlers (`Tree`, `Click`, `Hover`, `Scroll`, `Key`, `Action`,
//! `Capture`, `Frames`) for `ShellDriver`.

use std::fs;
use std::path::Path;

use gary_protocol::{Request, Response};
use gary_types::{BarSection, PluginKind, SlotKey, SurfaceAddress};

use crate::driver::ShellDriver;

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
    if target.plugin.as_str() == "builtin.bar" {
        let displays: Vec<serde_json::Value> = driver
            .shell()
            .surfaces()
            .displays()
            .iter()
            .map(|d| {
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
                serde_json::json!({
                    "display": d.id.as_str(),
                    "frame": d.frame,
                    "notch": d.notch,
                    "sections": sections,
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

    Response::ok_json(serde_json::json!({
        "target": target.to_string(),
        "kind": "surface",
        "mounts": mounts,
        "vmLoaded": driver.has_plugin_vm(&target.plugin),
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

    const EMPTY_PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0B, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x60,
        0x00, 0x02, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00,
        0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    match fs::write(path, EMPTY_PNG_1X1) {
        Ok(()) => Response::ok_json(serde_json::json!({
            "target": target.to_string(),
            "path": output_path,
            "bytes": EMPTY_PNG_1X1.len(),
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
