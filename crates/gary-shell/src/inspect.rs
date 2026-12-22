//! Native Rune UI inspection and automation IPC handlers (`Tree`, `Click`, `Hover`, `Scroll`,
//! `Key`, `Action`, `Capture`, `Frames`) for `ShellDriver`.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::driver::ShellDriver;
use crate::headless::{FrameOptions, HeadlessInteraction, InteractionOutcome, SurfaceSnapshot};
use gary_core::MountState;
use gary_plugin_sdk::UiEvent;
use gary_protocol::{Request, Response};
use gary_types::{BarSection, Instant, PluginId, SurfaceAddress, WallTime};

const CAPTURE_SCALE: f32 = 2.0;
const TREE_FRAME_OPTS: FrameOptions = FrameOptions {
    scale: CAPTURE_SCALE,
    dark: true,
    render_png: false,
    collect_elements: true,
};
const CAPTURE_FRAME_OPTS: FrameOptions = FrameOptions {
    scale: CAPTURE_SCALE,
    dark: true,
    render_png: true,
    collect_elements: false,
};

fn is_bar_target(target: &SurfaceAddress) -> bool {
    target.plugin.as_str() == "builtin.bar"
}

const fn bar_section_key(section: BarSection) -> &'static str {
    match section {
        BarSection::Left => "left",
        BarSection::CenterBegin => "centerBegin",
        BarSection::Center => "center",
        BarSection::CenterEnd => "centerEnd",
        BarSection::Right => "right",
    }
}

const fn mount_state_label(state: &MountState) -> &'static str {
    match state {
        MountState::Mounted { .. } => "mounted",
        MountState::Parked { .. } => "parked",
    }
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

fn tree_elements_json(
    elements: &[crate::headless::HeadlessElement],
) -> Result<Vec<serde_json::Value>, Response> {
    elements
        .iter()
        .map(crate::headless::HeadlessElement::to_json)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| Response::err(format!("tree JSON serialize failed: {e}")))
}

fn handle_tree(driver: &mut ShellDriver, target: &SurfaceAddress) -> Response {
    if is_bar_target(target) {
        let display_count = driver.shell().surfaces().displays().len();
        let mut displays: Vec<serde_json::Value> = Vec::with_capacity(display_count);
        for idx in 0..display_count {
            let Some(d) = driver.shell().surfaces().displays().get(idx).cloned() else {
                continue;
            };
            let mut sections: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();
            for section in BarSection::ALL {
                let widgets: Vec<String> = driver
                    .shell()
                    .config()
                    .bar
                    .get(&section)
                    .map(|ids| ids.iter().map(|id| id.as_str().to_owned()).collect())
                    .unwrap_or_default();
                sections.insert(bar_section_key(section), widgets);
            }
            let height = driver.bar_height_for(&d);
            let snap = driver.bar_snapshot(idx);
            let (elements, overflow_warnings) =
                match snap.and_then(|s| driver.headless.render_bar(s, TREE_FRAME_OPTS).ok()) {
                    Some(frame) => {
                        let elements = match tree_elements_json(&frame.elements) {
                            Ok(els) => els,
                            Err(resp) => return resp,
                        };
                        (elements, frame.overflow_warnings)
                    }
                    None => (Vec::new(), Vec::new()),
                };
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
        .filter(|(k, _)| k.plugin == target.plugin && k.surface == target.surface)
        .map(|(k, state)| {
            serde_json::json!({
                "plugin": k.plugin.as_str(),
                "surface": k.surface.as_str(),
                "display": k.display.as_str(),
                "state": mount_state_label(state),
            })
        })
        .collect();

    let (size, elements, overflow_warnings) = match driver
        .resolve_surface_vm(&target.plugin, target.surface.as_str())
        .and_then(|(_, runtime, size)| {
            let snap = SurfaceSnapshot {
                runtime,
                surface: target.surface.as_str().to_owned(),
                tokens: driver.theme_tokens,
                artwork_url: driver.last_artwork_url.as_deref().map(str::to_owned),
            };
            driver
                .headless
                .render_surface(&target.to_string(), snap, size, TREE_FRAME_OPTS)
                .ok()
        }) {
        Some(frame) => {
            let elements = match tree_elements_json(&frame.elements) {
                Ok(els) => els,
                Err(resp) => return resp,
            };
            (
                Some([frame.logical_size.0, frame.logical_size.1]),
                elements,
                frame.overflow_warnings,
            )
        }
        None => (None, Vec::new(), Vec::new()),
    };

    Response::ok_json(serde_json::json!({
        "target": target.to_string(),
        "kind": "surface",
        "mounts": mounts,
        "pluginLoaded": driver.has_plugin(&target.plugin),
        "size": size,
        "elements": elements,
        "overflowWarnings": overflow_warnings,
    }))
}

fn try_interact(
    driver: &mut ShellDriver,
    target: &SurfaceAddress,
    interaction: HeadlessInteraction<'_>,
) -> Option<InteractionOutcome<(PluginId, UiEvent)>> {
    if is_bar_target(target)
        && let Some(snap) = driver.bar_snapshot(0)
    {
        return Some(driver.headless.interact_bar(snap, interaction));
    }
    if let Some((plugin, runtime, size)) =
        driver.resolve_surface_vm(&target.plugin, target.surface.as_str())
    {
        let snap = SurfaceSnapshot {
            runtime,
            surface: target.surface.as_str().to_owned(),
            tokens: driver.theme_tokens,
            artwork_url: driver.last_artwork_url.as_deref().map(str::to_owned),
        };
        let outcome = driver
            .headless
            .interact_surface(target.to_string(), snap, size, interaction);
        return Some(InteractionOutcome {
            matched: outcome.matched,
            events: outcome
                .events
                .into_iter()
                .map(|ev| (plugin.clone(), ev))
                .collect(),
        });
    }
    None
}

fn enqueue_and_respond(
    driver: &mut ShellDriver,
    target: &SurfaceAddress,
    method: &str,
    events: Vec<(PluginId, UiEvent)>,
) -> Response {
    let count = events.len();
    for (plugin, ev) in events {
        driver.enqueue_ui_event(plugin, ev);
    }
    Response::ok_json(serde_json::json!({
        "target": target.to_string(),
        "method": method,
        "handled": count > 0,
        "events": count,
    }))
}

fn handle_click_or_action(
    driver: &mut ShellDriver,
    target: &SurfaceAddress,
    method: &str,
    query: &str,
) -> Response {
    if let Some(outcome) = try_interact(driver, target, HeadlessInteraction::Click(query)) {
        return enqueue_and_respond(driver, target, method, outcome.events);
    }
    Response::ok_json(serde_json::json!({
        "target": target.to_string(),
        "method": method,
        "handled": false,
    }))
}

fn handle_hover(driver: &mut ShellDriver, target: &SurfaceAddress, key: &str) -> Response {
    let handled = try_interact(driver, target, HeadlessInteraction::Hover(key))
        .is_some_and(|outcome| outcome.matched);
    Response::ok_json(serde_json::json!({
        "target": target.to_string(),
        "method": "onHover",
        "handled": handled,
    }))
}

fn handle_scroll(driver: &mut ShellDriver, target: &SurfaceAddress, dx: f64, dy: f64) -> Response {
    if let Some(outcome) = try_interact(
        driver,
        target,
        HeadlessInteraction::Scroll {
            dx: dx as f32,
            dy: dy as f32,
        },
    ) {
        return enqueue_and_respond(driver, target, "onScroll", outcome.events);
    }
    Response::ok_json(serde_json::json!({
        "target": target.to_string(),
        "method": "onScroll",
        "handled": false,
    }))
}

fn handle_key(
    driver: &mut ShellDriver,
    now: Instant,
    wall: WallTime,
    target: &SurfaceAddress,
    key: &str,
) -> Response {
    let handled = if key.eq_ignore_ascii_case("escape") && driver.is_surface_mounted(target) {
        driver.dismiss_open_surfaces(now, wall);
        true
    } else {
        false
    };
    Response::ok_json(serde_json::json!({
        "target": target.to_string(),
        "method": "onKey",
        "handled": handled,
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
        let text = match serde_json::to_string_pretty(&tree) {
            Ok(s) => s,
            Err(e) => return Response::err(format!("capture JSON serialize failed: {e}")),
        };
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
        driver.headless.render_bar(snap, CAPTURE_FRAME_OPTS)
    } else {
        let Some((_, runtime, size)) =
            driver.resolve_surface_vm(&target.plugin, target.surface.as_str())
        else {
            return Response::err(format!("capture failed: no loaded plugin for {target}"));
        };
        let snap = SurfaceSnapshot {
            runtime,
            surface: target.surface.as_str().to_owned(),
            tokens: driver.theme_tokens,
            artwork_url: driver.last_artwork_url.as_deref().map(str::to_owned),
        };
        driver
            .headless
            .render_surface(&target.to_string(), snap, size, CAPTURE_FRAME_OPTS)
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
        "loadedPlugins": driver.loaded_plugin_count(),
        "activeFeeds": driver.active_feed_count(),
        "mountedSurfaces": driver.shell().surfaces().mounts().len(),
        "displays": driver.shell().surfaces().displays().len(),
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
