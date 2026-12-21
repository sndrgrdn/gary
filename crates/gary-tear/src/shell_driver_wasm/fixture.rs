use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use gary_types::platform::fake::FakePlatform;
use gary_types::{CapabilityName, Platform, Topic, TopicCapability};
use gary_wasm::wit::ui;
use gary_wasm::{WasmEngine, WasmPluginSlot};
use tear_host::Failure;

pub struct ProbeFixture {
    pub bytes: Vec<u8>,
    pub bar_press: u32,
    pub bar_middle_press: u32,
    pub bar_scroll: u32,
    pub volume_slider: u32,
    pub brightness_slider: u32,
    pub radio_toggle: u32,
    pub awake_segmented: u32,
    pub hide_surfaces_press: u32,
    pub surface_timer_press: u32,
}

static PROBE_FIXTURE: OnceLock<Result<ProbeFixture, String>> = OnceLock::new();

fn probe_wasm_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/wasm-probe/probe.wasm")
}

pub fn load_probe_fixture() -> Result<&'static ProbeFixture, Failure> {
    let res = PROBE_FIXTURE.get_or_init(|| {
        let path = probe_wasm_path();
        let bytes = fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let engine = WasmEngine::new().map_err(|e| format!("engine: {e}"))?;
        let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
        let topics: BTreeSet<Topic> = [CapabilityName::Clock, CapabilityName::Audio]
            .into_iter()
            .filter_map(|c| TopicCapability::new(c).ok().map(Topic::Capability))
            .collect();

        let mut bar_slot = WasmPluginSlot::load_bytes(
            &engine,
            &bytes,
            "fixture.bar",
            Arc::clone(&platform),
            BTreeSet::new(),
            topics.clone(),
        )
        .map_err(|e| format!("load bar: {e}"))?;
        let bar_tree = bar_slot
            .render("bar")
            .map_err(|e| format!("render bar: {e}"))?
            .ok_or_else(|| "bar returned None".to_owned())?;
        let (bar_press, bar_middle_press, bar_scroll) = bar_tree
            .nodes
            .iter()
            .find_map(|n| match n {
                ui::Node::BarPill(p) => Some((p.on_press?, p.on_middle_press?, p.on_scroll?)),
                _ => None,
            })
            .ok_or_else(|| "bar pill missing action ids".to_owned())?;

        let mut main_slot = WasmPluginSlot::load_bytes(
            &engine,
            &bytes,
            "fixture.main",
            platform,
            BTreeSet::new(),
            topics,
        )
        .map_err(|e| format!("load main: {e}"))?;
        let main_tree = main_slot
            .render("main")
            .map_err(|e| format!("render main: {e}"))?
            .ok_or_else(|| "main returned None".to_owned())?;

        let mut sliders = Vec::new();
        let mut radio_toggle = None;
        let mut awake_segmented = None;
        let mut hide_surfaces_press = None;
        let mut surface_timer_press = None;
        for node in &main_tree.nodes {
            match node {
                ui::Node::Slider(s) => {
                    if let Some(id) = s.on_change {
                        sliders.push(id);
                    }
                }
                ui::Node::ToggleSwitch(t) => radio_toggle = t.on_toggle,
                ui::Node::Segmented(s) => awake_segmented = s.on_select,
                ui::Node::ListRow(r) => {
                    if r.label == "Hide Surfaces" {
                        hide_surfaces_press = r.on_press;
                    } else if r.label == "Surface & Timer" {
                        surface_timer_press = r.on_press;
                    }
                }
                _ => {}
            }
        }
        let volume_slider = sliders
            .first()
            .copied()
            .ok_or_else(|| "missing volume slider".to_owned())?;
        let brightness_slider = sliders
            .get(1)
            .copied()
            .ok_or_else(|| "missing brightness slider".to_owned())?;
        Ok(ProbeFixture {
            bytes,
            bar_press,
            bar_middle_press,
            bar_scroll,
            volume_slider,
            brightness_slider,
            radio_toggle: radio_toggle.ok_or_else(|| "missing radio toggle".to_owned())?,
            awake_segmented: awake_segmented.ok_or_else(|| "missing awake segmented".to_owned())?,
            hide_surfaces_press: hide_surfaces_press
                .ok_or_else(|| "missing hide surfaces row".to_owned())?,
            surface_timer_press: surface_timer_press
                .ok_or_else(|| "missing surface timer row".to_owned())?,
        })
    });
    res.as_ref()
        .map_err(|msg| Failure::assert("probe-fixture", msg.clone()))
}
