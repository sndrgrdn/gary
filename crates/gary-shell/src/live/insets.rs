//! Publishes live per-display reserved edge insets to `~/.config/gary/insets.json` so tiling
//! window managers (`gary-wm`) can union Gary's active bar/dock surfaces with macOS `visibleFrame`
//! without per-display manual overrides or double-counting.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use gary_types::{DisplayId, DisplayInfo};
use serde::Serialize;

use super::{BuiltinBar, LiveAppState};

const MAX_INSET_PT: f64 = 10_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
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

pub(super) fn compute_display_insets(
    displays: &[DisplayInfo],
    builtin_bar_displays: &[&DisplayId],
    bar_height_of: impl Fn(&DisplayInfo) -> f32,
) -> BTreeMap<String, EdgeInsets> {
    let mut out = BTreeMap::new();
    for display in displays {
        let mut edge = EdgeInsets::default();
        if builtin_bar_displays.iter().any(|id| **id == display.id) {
            edge.top = edge.top.max(round_pt(f64::from(bar_height_of(display))));
        }
        if !edge.is_empty() {
            out.insert(display.id.as_str().to_owned(), edge);
        }
    }
    out
}

pub(super) fn format_insets_json(
    pid: u32,
    displays: &BTreeMap<String, EdgeInsets>,
) -> Result<String, serde_json::Error> {
    #[derive(Serialize)]
    struct InsetsPayload<'a> {
        pid: u32,
        displays: &'a BTreeMap<String, EdgeInsets>,
    }
    serde_json::to_string_pretty(&InsetsPayload { pid, displays })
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
        let json = match format_insets_json(self.pid, &insets) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("gary: failed to serialize insets.json: {e}");
                return;
            }
        };
        let payload = format!("{json}\n");
        if let Err(e) = gary_config::atomic::write_atomic(&self.path, payload.as_bytes()) {
            eprintln!("gary: failed to persist insets.json: {e}");
        } else {
            self.last = Some(insets);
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
        let builtin_refs: Vec<&DisplayId> = builtin_displays.iter().collect();
        compute_display_insets(shell.surfaces().displays(), &builtin_refs, |d| {
            drv.bar_height_for(d)
        })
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
