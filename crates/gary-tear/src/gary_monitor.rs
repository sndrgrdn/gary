//! Synchronous zero-wait Tear model for the built-in `gary.monitor` plugin.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gary_core::Event;
use gary_protocol::Request;
use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{
    BrightnessDisplay, BrightnessSnapshot, CapabilityName, DisplayId, DisplayInfo, Platform, Rect,
    SurfaceAddress, Topic, TopicCapability, TopicPayload, WallTime,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::plugin_harness::PluginHarness;
use crate::ui_check::{PANEL_SHADOW_PAD, PANEL_VIEWPORT, VisualOpts};

const MONITOR_ID: &str = "gary.monitor";
const BAR_TARGET: &str = "builtin.bar";
const PANEL_TARGET: &str = "gary.monitor:panel";
const BRIGHTNESS_STEP: f32 = 0.05;
const LONG_DISPLAY_NAME: &str = "Studio Display 5K Ultra-Fine Reference Monitor (HDMI-2)";

static MATRIX_CHECKED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum MonitorAction {
    PublishBrightness { displays: Vec<BrightnessDisplay> },
    ClickBar,
    ScrollBar { dy: f64 },
    SetEnabled { enabled: bool },
}

fn shell_config_json(enabled: bool) -> String {
    if enabled {
        format!(r#"{{ "enabled": ["{MONITOR_ID}"], "bar": {{ "right": ["{MONITOR_ID}"] }} }}"#)
    } else {
        r#"{ "enabled": [] }"#.to_owned()
    }
}

fn clamp_unit(raw: f32) -> f32 {
    if !raw.is_finite() || raw <= 0.0 {
        0.0
    } else if raw >= 1.0 {
        1.0
    } else {
        raw
    }
}

fn primary_brightness(snap: Option<&BrightnessSnapshot>) -> Option<f32> {
    let snap = snap?;
    let primary = snap
        .displays
        .iter()
        .find(|d| d.builtin && d.brightness.is_some())
        .or_else(|| snap.displays.iter().find(|d| d.brightness.is_some()))?;
    primary.brightness.map(clamp_unit)
}

fn expected_scroll_mutation(
    enabled: bool,
    snap: Option<&BrightnessSnapshot>,
    dy: f64,
) -> Option<FakeMutation> {
    if !enabled || !dy.is_finite() || dy == 0.0 {
        return None;
    }
    let current = primary_brightness(snap)?;
    let delta = if dy > 0.0 {
        BRIGHTNESS_STEP
    } else {
        -BRIGHTNESS_STEP
    };
    Some(FakeMutation::SetBrightness(
        None,
        clamp_unit(current + delta),
    ))
}

fn display_label(d: &BrightnessDisplay) -> &str {
    if d.builtin {
        "Built-in Display"
    } else {
        d.id.as_str()
    }
}

pub struct MonitorApp {
    harness: PluginHarness,
    fake: Arc<FakePlatform>,
    enabled: bool,
    panel_open: bool,
    brightness: Option<BrightnessSnapshot>,
    last_feed: Option<BrightnessSnapshot>,
}

fn check_visual_matrix() -> Result<(), Failure> {
    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
    let mut harness = PluginHarness::boot(
        "monitor-mx",
        &shell_config_json(true),
        platform,
        4648,
        |_| Ok(()),
    )?;
    let tc = TopicCapability::try_new(CapabilityName::Brightness)
        .ok_or_else(|| Failure::assert("topic-cap", "Brightness has no topic"))?;
    let cases = [
        vec![],
        vec![BrightnessDisplay {
            id: "ext-none".to_owned(),
            builtin: false,
            brightness: None,
        }],
        vec![BrightnessDisplay {
            id: "cg-1".to_owned(),
            builtin: true,
            brightness: Some(0.0),
        }],
        vec![BrightnessDisplay {
            id: "cg-1".to_owned(),
            builtin: true,
            brightness: Some(1.0),
        }],
        vec![
            BrightnessDisplay {
                id: "cg-1".to_owned(),
                builtin: true,
                brightness: Some(0.42),
            },
            BrightnessDisplay {
                id: LONG_DISPLAY_NAME.to_owned(),
                builtin: false,
                brightness: Some(0.85),
            },
        ],
    ];
    let allowed = [LONG_DISPLAY_NAME];
    let opts = VisualOpts::panel(PANEL_SHADOW_PAD);
    for displays in cases {
        let has_long = displays.iter().any(|d| d.id == LONG_DISPLAY_NAME);
        let case_opts = if has_long {
            opts.allow_text_cut(&allowed)
        } else {
            opts
        };
        let has_display = displays.iter().any(|d| d.brightness.is_some());
        let snap = BrightnessSnapshot { displays };
        harness.now_ms += 10;
        let now = harness.now();
        harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::Brightness(Arc::new(snap)),
            },
        );
        harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
        let els = harness.check_bar_and_panel_visuals(MONITOR_ID, Some("panel"), &case_opts)?;
        if has_display {
            let has_icon_slot = els.iter().any(|e| {
                !e.exiting && (e.rect[2] - 26.0).abs() <= 0.5 && (e.rect[3] - 26.0).abs() <= 0.5
            });
            if !has_icon_slot {
                return Err(Failure::assert(
                    "monitor-slider-icon-slot",
                    "expected 26x26 leading brightness icon slot matching gary.audio",
                ));
            }
        }
    }
    Ok(())
}

impl MonitorApp {
    fn open() -> Result<Self, Failure> {
        if !MATRIX_CHECKED.load(Ordering::Relaxed) {
            check_visual_matrix()?;
            MATRIX_CHECKED.store(true, Ordering::Relaxed);
        }
        let fake = Arc::new(FakePlatform::new());
        let display = DisplayInfo {
            id: DisplayId::parse("cg-1").map_err(|e| Failure::assert("disp", e.to_string()))?,
            index: 0,
            frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
            band: 38.0,
            notch: None,
            refresh_rate: 120,
        };
        fake.set_displays(vec![display]);
        let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
        let harness =
            PluginHarness::boot("monitor", &shell_config_json(true), platform, 4646, |_| {
                Ok(())
            })?;
        let initial_feed = fake.brightness_snapshot();
        Ok(Self {
            harness,
            fake,
            enabled: true,
            panel_open: false,
            brightness: Some(initial_feed.clone()),
            last_feed: Some(initial_feed),
        })
    }

    fn publish_brightness(&mut self, snap: BrightnessSnapshot) -> Result<(), Failure> {
        let tc = TopicCapability::try_new(CapabilityName::Brightness)
            .ok_or_else(|| Failure::assert("topic-cap", "Brightness has no topic"))?;
        self.harness.now_ms += 10;
        let now = self.harness.now();
        self.harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::Brightness(Arc::new(snap)),
            },
        );
        self.harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
        Ok(())
    }

    fn assert_bar_matches(&mut self) -> Result<(), Failure> {
        let elements = self.harness.bar_elements()?;
        let has_pill = elements
            .iter()
            .any(|el| el.get("label").and_then(Value::as_str) == Some("Monitor"));
        if has_pill != self.enabled {
            return Err(Failure::mismatch(
                "monitor-bar-pill",
                self.enabled,
                has_pill,
            ));
        }
        Ok(())
    }

    fn assert_panel_matches(&mut self) -> Result<(), Failure> {
        if !self.enabled || !self.panel_open {
            return Ok(());
        }
        let elements = self.harness.surface_elements(PANEL_TARGET)?;
        let controllable: Vec<(&BrightnessDisplay, f32)> = self
            .brightness
            .iter()
            .flat_map(|s| s.displays.iter())
            .filter_map(|d| d.brightness.map(|level| (d, level)))
            .collect();
        if controllable.is_empty() {
            let has_empty = elements.iter().any(|el| {
                el.get("text").and_then(Value::as_str) == Some("No controllable displays")
            });
            if !has_empty {
                return Err(Failure::assert(
                    "missing-empty-state",
                    format!("expected 'No controllable displays' in {elements:?}"),
                ));
            }
            return Ok(());
        }
        for (display, raw_level) in controllable {
            let label = display_label(display);
            let has_slider = elements
                .iter()
                .any(|el| el.get("label").and_then(Value::as_str) == Some(label));
            if !has_slider {
                return Err(Failure::assert(
                    "missing-display-slider",
                    format!("expected slider {label:?} in {elements:?}"),
                ));
            }
            let pct_text = format!("{}%", (clamp_unit(raw_level) * 100.0).round() as u32);
            let has_pct = elements
                .iter()
                .any(|el| el.get("text").and_then(Value::as_str) == Some(pct_text.as_str()));
            if !has_pct {
                return Err(Failure::assert(
                    "missing-display-pct",
                    format!("expected percentage label {pct_text:?} for {label:?} in {elements:?}"),
                ));
            }
        }
        Ok(())
    }

    fn apply(&mut self, action: MonitorAction) -> Result<Value, Failure> {
        match action {
            MonitorAction::PublishBrightness { displays } => {
                let count = displays.len();
                let snap = BrightnessSnapshot { displays };
                self.brightness = Some(snap.clone());
                self.publish_brightness(snap)?;
                self.assert_bar_matches()?;
                self.assert_panel_matches()?;
                if self.enabled && self.panel_open {
                    let has_long = self
                        .brightness
                        .as_ref()
                        .is_some_and(|b| b.displays.iter().any(|d| d.id == LONG_DISPLAY_NAME));
                    let allowed = [LONG_DISPLAY_NAME];
                    let base = VisualOpts::panel(PANEL_SHADOW_PAD);
                    let opts = if has_long {
                        base.allow_text_cut(&allowed)
                    } else {
                        base
                    };
                    let _ = self.harness.check_surface_layout(
                        MONITOR_ID,
                        "panel",
                        PANEL_VIEWPORT,
                        &opts,
                    )?;
                }
                Ok(json!({ "displays": count }))
            }
            MonitorAction::ClickBar => {
                let res = self.harness.click(BAR_TARGET, "Monitor".to_owned())?;
                if self.enabled {
                    let now = self.harness.now();
                    self.harness
                        .driver_mut()
                        .flush_plugin_events(now, WallTime::EPOCH);
                    self.panel_open = !self.panel_open;
                    self.assert_panel_matches()?;
                }
                Ok(res)
            }
            MonitorAction::ScrollBar { dy } => {
                let _ignored = self.fake.take_mutations();
                let expected = expected_scroll_mutation(self.enabled, self.brightness.as_ref(), dy);
                let target = SurfaceAddress::parse(BAR_TARGET)
                    .map_err(|e| Failure::assert("addr", e.to_string()))?;
                let res = self.harness.ipc(Request::Scroll {
                    target,
                    dx: 0.0,
                    dy,
                })?;
                let now = self.harness.now();
                self.harness
                    .driver_mut()
                    .flush_plugin_events(now, WallTime::EPOCH);
                let mutations = self.fake.take_mutations();
                match expected {
                    Some(expected_mut) => {
                        if mutations.as_slice() != std::slice::from_ref(&expected_mut) {
                            return Err(Failure::assert(
                                "monitor-scroll-mutation",
                                format!("expected {expected_mut:?} for dy={dy}, got {mutations:?}"),
                            ));
                        }
                        let feed_snap = self.fake.brightness_snapshot();
                        if self.last_feed.as_ref() != Some(&feed_snap) {
                            self.last_feed = Some(feed_snap.clone());
                            self.brightness = Some(feed_snap);
                        }
                    }
                    None => {
                        if !mutations.is_empty() {
                            return Err(Failure::assert(
                                "unexpected-brightness-mutation",
                                format!("expected no mutations for dy={dy}, got {mutations:?}"),
                            ));
                        }
                    }
                }
                self.assert_panel_matches()?;
                Ok(res)
            }
            MonitorAction::SetEnabled { enabled } => {
                self.enabled = enabled;
                if !enabled {
                    self.panel_open = false;
                    self.last_feed = None;
                }
                self.harness.reload_config(&shell_config_json(enabled))?;
                if enabled && let Some(snap) = self.brightness.clone() {
                    self.publish_brightness(snap)?;
                } else {
                    let now = self.harness.now();
                    self.harness
                        .driver_mut()
                        .flush_plugin_events(now, WallTime::EPOCH);
                }
                self.assert_bar_matches()?;
                Ok(json!({ "enabled": enabled }))
            }
        }
    }
}

struct MonitorHost;

impl Host for MonitorHost {
    type App = MonitorApp;
    type Action = MonitorAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<MonitorApp, Failure> {
        MonitorApp::open()
    }

    fn act(
        &self,
        app: &mut MonitorApp,
        action: MonitorAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &MonitorApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "enabled": app.enabled,
            "panelOpen": app.panel_open,
            "displays": app.brightness.as_ref().map_or(0, |b| b.displays.len()),
        }))
    }
}

pub struct GaryMonitorTest;

impl Test for GaryMonitorTest {
    type State = ();
    type Action = MonitorAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-monitor".to_owned(),
            description: Some(
                "gary.monitor menu bar item and panel: synchronous Brightness topic updates, scroll mutation, empty state, enable/disable"
                    .to_owned(),
            ),
            max_steps: Some(14),
            bug: None,
            services: None,
            hosts: vec!["monitor".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("monitor", MonitorHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<MonitorAction>> {
        vec![
            Choice::exact(MonitorAction::PublishBrightness {
                displays: vec![BrightnessDisplay {
                    id: "cg-1".to_owned(),
                    builtin: true,
                    brightness: Some(0.75),
                }],
            })
            .weight(3),
            Choice::exact(MonitorAction::PublishBrightness {
                displays: vec![BrightnessDisplay {
                    id: "cg-1".to_owned(),
                    builtin: true,
                    brightness: Some(0.0),
                }],
            }),
            Choice::exact(MonitorAction::PublishBrightness {
                displays: vec![BrightnessDisplay {
                    id: "cg-1".to_owned(),
                    builtin: true,
                    brightness: Some(1.0),
                }],
            }),
            Choice::exact(MonitorAction::PublishBrightness {
                displays: vec![
                    BrightnessDisplay {
                        id: "cg-1".to_owned(),
                        builtin: true,
                        brightness: Some(0.4),
                    },
                    BrightnessDisplay {
                        id: LONG_DISPLAY_NAME.to_owned(),
                        builtin: false,
                        brightness: Some(0.85),
                    },
                ],
            })
            .weight(3),
            Choice::exact(MonitorAction::PublishBrightness {
                displays: vec![BrightnessDisplay {
                    id: "cg-3".to_owned(),
                    builtin: false,
                    brightness: None,
                }],
            })
            .weight(2),
            Choice::exact(MonitorAction::PublishBrightness {
                displays: Vec::new(),
            })
            .weight(2),
            Choice::exact(MonitorAction::ClickBar).weight(3),
            Choice::exact(MonitorAction::ScrollBar { dy: 12.0 }).weight(2),
            Choice::exact(MonitorAction::ScrollBar { dy: -12.0 }).weight(2),
            Choice::exact(MonitorAction::ScrollBar { dy: 0.0 }),
            Choice::exact(MonitorAction::SetEnabled { enabled: false }),
            Choice::exact(MonitorAction::SetEnabled { enabled: true }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: MonitorAction) -> Result<(), Failure> {
        w.send("monitor", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<MonitorApp>("monitor");
        app.harness
            .check_plugin_invariants(MONITOR_ID, app.enabled)?;
        app.fake
            .check_invariants()
            .map_err(|v| Failure::assert("fake-invariants", v.to_string()))
    }
}
