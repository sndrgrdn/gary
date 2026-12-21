//! Publishes live per-display reserved edge insets to `~/.config/gary/insets.json` so tiling
//! window managers (`gary-wm`) can union Gary's active bar/dock surfaces with macOS `visibleFrame`
//! without per-display manual overrides or double-counting.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use gary_types::{DisplayId, DisplayInfo, DockEdge, Rect};

use super::{BuiltinBar, LiveAppState};

const MAX_INSET_PT: f64 = 10_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct EdgeInsets {
    pub top: u32,
    pub bottom: u32,
    pub left: u32,
    pub right: u32,
}

impl EdgeInsets {
    const fn is_empty(self) -> bool {
        self.top == 0 && self.bottom == 0 && self.left == 0 && self.right == 0
    }
}

fn round_pt(v: f64) -> u32 {
    if !v.is_finite() || v <= 0.0 {
        return 0;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0.0..=MAX_INSET_PT"
    )]
    {
        v.min(MAX_INSET_PT).round() as u32
    }
}

fn edge_inset_for_bar_surface(display: Rect, surface: Rect) -> EdgeInsets {
    let mut out = EdgeInsets::default();
    if surface.size.width <= 0.0 || surface.size.height <= 0.0 {
        return out;
    }
    let horizontal = surface.size.width >= surface.size.height;
    if horizontal {
        let dist_top = (surface.origin.y - display.origin.y).abs();
        let dist_bottom = ((display.origin.y + display.size.height)
            - (surface.origin.y + surface.size.height))
            .abs();
        if dist_top <= dist_bottom {
            let bottom = (surface.origin.y + surface.size.height) - display.origin.y;
            if bottom < display.size.height * 0.5 {
                out.top = round_pt(bottom);
            }
        } else {
            let from_bottom = (display.origin.y + display.size.height) - surface.origin.y;
            if from_bottom < display.size.height * 0.5 {
                out.bottom = round_pt(from_bottom);
            }
        }
    } else {
        let dist_left = (surface.origin.x - display.origin.x).abs();
        let dist_right = ((display.origin.x + display.size.width)
            - (surface.origin.x + surface.size.width))
            .abs();
        if dist_left <= dist_right {
            let right = (surface.origin.x + surface.size.width) - display.origin.x;
            if right < display.size.width * 0.5 {
                out.left = round_pt(right);
            }
        } else {
            let from_right = (display.origin.x + display.size.width) - surface.origin.x;
            if from_right < display.size.width * 0.5 {
                out.right = round_pt(from_right);
            }
        }
    }
    out
}

pub(super) fn compute_display_insets(
    displays: &[DisplayInfo],
    builtin_bar_displays: &[&DisplayId],
    bar_height_of: impl Fn(&DisplayInfo) -> f32,
    custom_bar_surfaces: &[(DisplayId, Rect)],
    dock_reserve: Option<(DockEdge, f64)>,
) -> BTreeMap<String, EdgeInsets> {
    let mut out = BTreeMap::new();
    for display in displays {
        let mut edge = EdgeInsets::default();
        if builtin_bar_displays.iter().any(|id| **id == display.id) {
            edge.top = edge.top.max(round_pt(f64::from(bar_height_of(display))));
        }
        for (disp_id, rect) in custom_bar_surfaces {
            if *disp_id == display.id {
                let s = edge_inset_for_bar_surface(display.frame, *rect);
                edge.top = edge.top.max(s.top);
                edge.bottom = edge.bottom.max(s.bottom);
                edge.left = edge.left.max(s.left);
                edge.right = edge.right.max(s.right);
            }
        }
        if display.is_main()
            && let Some((dock_edge, size)) = dock_reserve
        {
            let pts = round_pt(size);
            match dock_edge {
                DockEdge::Bottom => edge.bottom = edge.bottom.max(pts),
                DockEdge::Left => edge.left = edge.left.max(pts),
                DockEdge::Right => edge.right = edge.right.max(pts),
            }
        }
        if !edge.is_empty() {
            out.insert(display.id.as_str().to_owned(), edge);
        }
    }
    out
}

pub(super) fn format_insets_json(pid: u32, displays: &BTreeMap<String, EdgeInsets>) -> String {
    let mut obj = serde_json::Map::new();
    obj.insert("pid".to_owned(), serde_json::Value::from(pid));
    let mut disp_map = serde_json::Map::new();
    for (id, e) in displays {
        let mut entry = serde_json::Map::new();
        entry.insert("top".to_owned(), serde_json::Value::from(e.top));
        entry.insert("bottom".to_owned(), serde_json::Value::from(e.bottom));
        entry.insert("left".to_owned(), serde_json::Value::from(e.left));
        entry.insert("right".to_owned(), serde_json::Value::from(e.right));
        disp_map.insert(id.clone(), serde_json::Value::Object(entry));
    }
    obj.insert("displays".to_owned(), serde_json::Value::Object(disp_map));
    serde_json::to_string_pretty(&serde_json::Value::Object(obj)).unwrap_or_default()
}

pub(super) struct InsetsPublisher {
    path: PathBuf,
    pid: u32,
    last: Option<BTreeMap<String, EdgeInsets>>,
}

impl InsetsPublisher {
    #[must_use]
    pub fn new(path: PathBuf, pid: u32) -> Self {
        Self {
            path,
            pid,
            last: None,
        }
    }

    pub fn sync(&mut self, insets: BTreeMap<String, EdgeInsets>) {
        if self.last.as_ref() == Some(&insets) {
            return;
        }
        if insets.is_empty() {
            drop(fs::remove_file(&self.path));
            self.last = Some(insets);
            return;
        }
        if let Some(parent) = self.path.parent() {
            drop(fs::create_dir_all(parent));
        }
        let payload = format!("{}\n", format_insets_json(self.pid, &insets));
        let tmp = self
            .path
            .with_file_name(format!(".insets.json.{}.tmp", self.pid));
        if fs::write(&tmp, payload).is_ok() {
            if fs::rename(&tmp, &self.path).is_ok() {
                self.last = Some(insets);
            } else {
                drop(fs::remove_file(&tmp));
            }
        }
    }

    pub fn clear(&mut self) {
        drop(fs::remove_file(&self.path));
        self.last = None;
    }
}

impl Drop for InsetsPublisher {
    fn drop(&mut self) {
        self.clear();
    }
}

pub(super) fn sync_live_insets(state: &mut LiveAppState) {
    let builtin_displays: Vec<DisplayId> = match &state.builtin_bar {
        BuiltinBar::Enabled { overlays } => overlays.keys().cloned().collect(),
        BuiltinBar::Disabled => Vec::new(),
    };
    let insets = {
        let drv = state.driver.borrow();
        let shell = drv.shell();
        let custom_bars: Vec<(DisplayId, Rect)> = Vec::new();
        let builtin_refs: Vec<&DisplayId> = builtin_displays.iter().collect();
        compute_display_insets(
            shell.surfaces().displays(),
            &builtin_refs,
            |d| drv.bar_height_for(d),
            &custom_bars,
            None,
        )
    };
    let bus_insets: BTreeMap<DisplayId, garyd_core::DisplayInsets> = insets
        .iter()
        .filter_map(|(id, e)| {
            DisplayId::parse(id).ok().map(|disp_id| {
                (
                    disp_id,
                    garyd_core::DisplayInsets {
                        top: f64::from(e.top),
                        bottom: f64::from(e.bottom),
                        left: f64::from(e.left),
                        right: f64::from(e.right),
                    },
                )
            })
        })
        .collect();
    state.insets_pub.sync(insets);
    state.daemon_bridge.update_insets(bus_insets);
}
