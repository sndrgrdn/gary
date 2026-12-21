//! Synchronous zero-wait Tear model for the built-in `gary.power` plugin.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use gary_core::Event;
use gary_protocol::Request;
use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{
    AwakeMode, BatterySnapshot, CapabilityName, DiagnosticsSnapshot, DisplayId, DisplayInfo,
    DockEdge, PermissionsPort, Platform, PowerAction, RasterImage, SurfaceAddress, SurfaceLayer,
    Topic, TopicCapability, TopicPayload, WallTime,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::plugin_harness::PluginHarness;
use crate::ui_check::{PANEL_SHADOW_PAD, PANEL_VIEWPORT, VisualOpts};

const POWER_ID: &str = "gary.power";
const BAR_TARGET: &str = "builtin.bar";
const PANEL_TARGET: &str = "gary.power:main";

static MATRIX_CHECKED: AtomicBool = AtomicBool::new(false);

struct SymbolSpyPlatform {
    inner: Arc<FakePlatform>,
    symbols: Arc<Mutex<Vec<String>>>,
}

impl Platform for SymbolSpyPlatform {
    fn permissions(&self) -> &dyn PermissionsPort {
        self.inner.permissions()
    }
    fn window_level(&self, layer: SurfaceLayer) -> isize {
        self.inner.window_level(layer)
    }
    fn snapshot_displays(&self) -> Vec<DisplayInfo> {
        self.inner.snapshot_displays()
    }
    fn get_brightness(&self, display: Option<&DisplayId>) -> Option<f32> {
        self.inner.get_brightness(display)
    }
    fn set_brightness(&self, display: Option<&DisplayId>, level: f32) -> bool {
        self.inner.set_brightness(display, level)
    }
    fn set_menubar_hidden(&self, hidden: bool) -> bool {
        self.inner.set_menubar_hidden(hidden)
    }
    fn get_dock_autohide(&self) -> Option<bool> {
        self.inner.get_dock_autohide()
    }
    fn set_dock_autohide(&self, enabled: bool) -> bool {
        self.inner.set_dock_autohide(enabled)
    }
    fn set_dock_reserve(&self, reserve: Option<(DockEdge, f64)>) -> bool {
        self.inner.set_dock_reserve(reserve)
    }
    fn rasterize_symbol(&self, name: &str, point_size: f64, scale: usize) -> Option<RasterImage> {
        let mut guard = self.symbols.lock().unwrap_or_else(PoisonError::into_inner);
        guard.push(name.to_owned());
        drop(guard);
        self.inner.rasterize_symbol(name, point_size, scale)
    }
    fn diagnostics(&self) -> DiagnosticsSnapshot {
        self.inner.diagnostics()
    }
}

fn check_visual_matrix() -> Result<(), Failure> {
    let fake = Arc::new(FakePlatform::new());
    let symbols = Arc::new(Mutex::new(Vec::new()));
    let spy: Arc<dyn Platform> = Arc::new(SymbolSpyPlatform {
        inner: Arc::clone(&fake),
        symbols: Arc::clone(&symbols),
    });
    let mut harness =
        PluginHarness::boot("power-mx", &shell_config_json(true), spy, 4649, |_| Ok(()))?;
    let tc = TopicCapability::try_new(CapabilityName::Battery)
        .ok_or_else(|| Failure::assert("battery-cap", "battery capability has no topic"))?;
    let opts = VisualOpts::panel(PANEL_SHADOW_PAD);

    let cases = [
        (
            "discharging-50",
            BatterySnapshot {
                present: true,
                percent: Some(50.0),
                charging: false,
                source: "battery".to_owned(),
            },
            "battery.50",
        ),
        (
            "ac-full-100",
            BatterySnapshot {
                present: true,
                percent: Some(100.0),
                charging: false,
                source: "ac".to_owned(),
            },
            "battery.100.bolt",
        ),
        (
            "ac-50",
            BatterySnapshot {
                present: true,
                percent: Some(50.0),
                charging: false,
                source: "ac".to_owned(),
            },
            "battery.100.bolt",
        ),
        (
            "low-power-15",
            BatterySnapshot {
                present: true,
                percent: Some(15.0),
                charging: false,
                source: "battery".to_owned(),
            },
            "battery.25",
        ),
        (
            "zero-percent",
            BatterySnapshot {
                present: true,
                percent: Some(0.0),
                charging: false,
                source: "battery".to_owned(),
            },
            "battery.0",
        ),
        (
            "charging-84",
            BatterySnapshot {
                present: true,
                percent: Some(84.0),
                charging: true,
                source: "ac".to_owned(),
            },
            "battery.100.bolt",
        ),
        (
            "desktop-no-battery",
            BatterySnapshot {
                present: false,
                percent: None,
                charging: false,
                source: "ac".to_owned(),
            },
            "bolt.fill",
        ),
    ];

    // Use a fresh harness/SymbolResolver per case so cached symbols never skip spy verification.
    for (idx, (tag, snap, expected_symbol)) in cases.into_iter().enumerate() {
        let case_fake = Arc::new(FakePlatform::new());
        let case_symbols = Arc::new(Mutex::new(Vec::new()));
        let case_spy: Arc<dyn Platform> = Arc::new(SymbolSpyPlatform {
            inner: Arc::clone(&case_fake),
            symbols: Arc::clone(&case_symbols),
        });
        let mut case_harness = PluginHarness::boot(
            &format!("power-mx-{idx}"),
            &shell_config_json(true),
            case_spy,
            4650 + idx as i32,
            |_| Ok(()),
        )?;
        case_harness.now_ms += 10;
        let now = case_harness.now();
        case_harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::Battery(Arc::new(snap)),
            },
        );
        case_harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
        let _ = case_harness.check_bar_and_panel_visuals(POWER_ID, Some("main"), &opts)?;
        let guard = case_symbols.lock().unwrap_or_else(PoisonError::into_inner);
        if !guard.iter().any(|s| s == expected_symbol) {
            return Err(Failure::assert(
                "power-bar-symbol",
                format!("{tag}: expected bar symbol {expected_symbol:?}, saw {guard:?}"),
            ));
        }
    }

    drop(symbols);

    for mode in ["System", "Display", "Off"] {
        let _ = harness.click(PANEL_TARGET, mode.to_owned())?;
        let now = harness.now();
        harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
        let _ = harness.check_bar_and_panel_visuals(POWER_ID, Some("main"), &opts)?;
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum PowerTestAction {
    PublishBattery {
        present: bool,
        percent: Option<f64>,
        charging: bool,
        source: String,
    },
    ClickBar,
    SelectAwake {
        mode: AwakeMode,
    },
    ClickPowerRow {
        action: PowerAction,
    },
    EscapePanel,
    SetEnabled {
        enabled: bool,
    },
}

fn shell_config_json(enabled: bool) -> String {
    if enabled {
        format!(r#"{{ "enabled": ["{POWER_ID}"], "bar": {{ "right": ["{POWER_ID}"] }} }}"#)
    } else {
        r#"{ "enabled": [] }"#.to_owned()
    }
}

fn awake_label(mode: AwakeMode) -> &'static str {
    match mode {
        AwakeMode::Off => "Off",
        AwakeMode::System => "System",
        AwakeMode::Display => "Display",
    }
}

fn power_row_label(action: PowerAction) -> &'static str {
    match action {
        PowerAction::Lock => "Lock Screen",
        PowerAction::Sleep => "Sleep",
        PowerAction::Restart => "Restart",
        PowerAction::ShutDown => "Shut Down",
        PowerAction::LogOut => "Log Out",
    }
}

fn expected_subtitle(snap: &BatterySnapshot) -> String {
    if !snap.present {
        return "AC Power".to_owned();
    }
    let status = if snap.charging {
        Some("Charging")
    } else if snap.source.eq_ignore_ascii_case("ac") {
        Some("AC Power")
    } else {
        None
    };
    let pct = snap
        .percent
        .filter(|p| p.is_finite())
        .map(|p| p.clamp(0.0, 100.0));
    match (pct, status) {
        (Some(p), Some(s)) => format!("{}% · {s}", p.round() as u32),
        (Some(p), None) => format!("{}%", p.round() as u32),
        (None, Some(s)) => s.to_owned(),
        (None, None) => "Battery".to_owned(),
    }
}

pub struct PowerApp {
    harness: PluginHarness,
    fake: Arc<FakePlatform>,
    enabled: bool,
    panel_open: bool,
    awake: AwakeMode,
    battery: Option<BatterySnapshot>,
}

impl PowerApp {
    fn open() -> Result<Self, Failure> {
        if !MATRIX_CHECKED.load(Ordering::Relaxed) {
            check_visual_matrix()?;
            MATRIX_CHECKED.store(true, Ordering::Relaxed);
        }
        let fake = Arc::new(FakePlatform::new());
        let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
        let harness = PluginHarness::boot(
            "power",
            &shell_config_json(true),
            platform,
            4646,
            |_| Ok(()),
        )?;
        Ok(Self {
            harness,
            fake,
            enabled: true,
            panel_open: false,
            awake: AwakeMode::Off,
            battery: None,
        })
    }

    fn publish_battery(&mut self, snap: BatterySnapshot) -> Result<(), Failure> {
        let tc = TopicCapability::try_new(CapabilityName::Battery)
            .ok_or_else(|| Failure::assert("battery-cap", "battery capability has no topic"))?;
        self.harness.now_ms += 10;
        let now = self.harness.now();
        self.harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::Battery(Arc::new(snap)),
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
            .any(|el| el.get("label").and_then(Value::as_str) == Some("Power"));
        if has_pill != self.enabled {
            return Err(Failure::mismatch("power-bar-pill", self.enabled, has_pill));
        }
        Ok(())
    }

    fn assert_panel_matches(&mut self) -> Result<(), Failure> {
        if !self.enabled || !self.panel_open {
            return Ok(());
        }
        let elements = self.harness.surface_elements(PANEL_TARGET)?;
        for required in [
            "Off",
            "System",
            "Display",
            "Lock Screen",
            "Sleep",
            "Restart",
            "Shut Down",
        ] {
            let present = elements
                .iter()
                .any(|el| el.get("label").and_then(Value::as_str) == Some(required));
            if !present {
                return Err(Failure::assert(
                    "missing-power-control",
                    format!("expected {required:?} in gary.power panel"),
                ));
            }
        }
        if let Some(snap) = self.battery.as_ref() {
            let subtitle = expected_subtitle(snap);
            let has_sub = elements
                .iter()
                .any(|el| el.get("text").and_then(Value::as_str) == Some(subtitle.as_str()));
            if !has_sub {
                return Err(Failure::assert(
                    "missing-battery-subtitle",
                    format!("expected subtitle {subtitle:?} in panel"),
                ));
            }
        }
        Ok(())
    }

    fn apply(&mut self, action: PowerTestAction) -> Result<Value, Failure> {
        match action {
            PowerTestAction::PublishBattery {
                present,
                percent,
                charging,
                source,
            } => {
                let snap = BatterySnapshot {
                    present,
                    percent,
                    charging,
                    source,
                };
                self.battery = Some(snap.clone());
                self.publish_battery(snap)?;
                self.assert_bar_matches()?;
                self.assert_panel_matches()?;
                if self.enabled && self.panel_open {
                    let _ = self.harness.check_surface_layout(
                        POWER_ID,
                        "main",
                        PANEL_VIEWPORT,
                        &VisualOpts::panel(PANEL_SHADOW_PAD),
                    )?;
                }
                Ok(json!({ "published": true }))
            }
            PowerTestAction::ClickBar => {
                let res = self.harness.click(BAR_TARGET, "Power".to_owned())?;
                if self.enabled {
                    self.panel_open = !self.panel_open;
                    self.assert_panel_matches()?;
                }
                Ok(res)
            }
            PowerTestAction::SelectAwake { mode } => {
                let _ignored = self.fake.take_mutations();
                let res = self
                    .harness
                    .click(PANEL_TARGET, awake_label(mode).to_owned())?;
                let now = self.harness.now();
                self.harness
                    .driver_mut()
                    .flush_plugin_events(now, WallTime::EPOCH);
                let mutations = self.fake.take_mutations();
                if self.enabled {
                    self.awake = mode;
                    let expected = FakeMutation::StayAwake(mode);
                    if !mutations.contains(&expected) {
                        return Err(Failure::assert(
                            "missing-stay-awake-mutation",
                            format!("expected {expected:?}, got {mutations:?}"),
                        ));
                    }
                    if self.fake.stay_awake_mode() != mode {
                        return Err(Failure::mismatch(
                            "stay-awake-mode",
                            format!("{mode:?}"),
                            format!("{:?}", self.fake.stay_awake_mode()),
                        ));
                    }
                } else if !mutations.is_empty() {
                    return Err(Failure::assert(
                        "unexpected-stay-awake-mutation",
                        format!("unexpected mutations {mutations:?}"),
                    ));
                }
                Ok(res)
            }
            PowerTestAction::ClickPowerRow { action } => {
                let _ignored = self.fake.take_mutations();
                let label = power_row_label(action);
                let res = self.harness.click(PANEL_TARGET, label.to_owned())?;
                let now = self.harness.now();
                self.harness
                    .driver_mut()
                    .flush_plugin_events(now, WallTime::EPOCH);
                let mutations = self.fake.take_mutations();
                if self.enabled {
                    let expected = FakeMutation::PowerAction(action);
                    if !mutations.contains(&expected) {
                        return Err(Failure::assert(
                            "missing-power-action-mutation",
                            format!("expected {expected:?}, got {mutations:?}"),
                        ));
                    }
                    self.panel_open = false;
                } else if !mutations.is_empty() {
                    return Err(Failure::assert(
                        "unexpected-power-action-mutation",
                        format!("unexpected mutations {mutations:?}"),
                    ));
                }
                Ok(res)
            }
            PowerTestAction::EscapePanel => {
                let target = SurfaceAddress::parse(PANEL_TARGET)
                    .map_err(|e| Failure::assert("addr", e.to_string()))?;
                let res = self.harness.ipc(Request::Key {
                    target,
                    key: "Escape".to_owned(),
                })?;
                let handled = res.get("handled").and_then(Value::as_bool) == Some(true);
                let expect_handled = self.enabled && self.panel_open;
                if handled != expect_handled {
                    return Err(Failure::mismatch("escape-handled", expect_handled, handled));
                }
                if expect_handled {
                    let now = self.harness.now();
                    self.harness
                        .driver_mut()
                        .flush_plugin_events(now, WallTime::EPOCH);
                    self.panel_open = false;
                }
                Ok(res)
            }
            PowerTestAction::SetEnabled { enabled } => {
                self.enabled = enabled;
                if !enabled {
                    self.panel_open = false;
                    self.awake = AwakeMode::Off;
                }
                self.harness.reload_config(&shell_config_json(enabled))?;
                if enabled && let Some(snap) = self.battery.clone() {
                    self.publish_battery(snap)?;
                } else {
                    let now = self.harness.now();
                    self.harness
                        .driver_mut()
                        .flush_plugin_events(now, WallTime::EPOCH);
                }
                if !enabled && self.fake.stay_awake_mode() != AwakeMode::Off {
                    return Err(Failure::mismatch(
                        "stay-awake-released-on-disable",
                        "Off",
                        format!("{:?}", self.fake.stay_awake_mode()),
                    ));
                }
                self.assert_bar_matches()?;
                Ok(json!({ "enabled": enabled }))
            }
        }
    }
}

struct PowerHost;

impl Host for PowerHost {
    type App = PowerApp;
    type Action = PowerTestAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<PowerApp, Failure> {
        PowerApp::open()
    }

    fn act(
        &self,
        app: &mut PowerApp,
        action: PowerTestAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &PowerApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "enabled": app.enabled,
            "panelOpen": app.panel_open,
            "awake": app.awake,
            "hasBattery": app.battery.is_some(),
        }))
    }
}

pub struct GaryPowerTest;

impl Test for GaryPowerTest {
    type State = ();
    type Action = PowerTestAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-power".to_owned(),
            description: Some(
                "gary.power menu bar item and panel: synchronous Battery topic updates, Stay Awake modes, power actions, enable/disable"
                    .to_owned(),
            ),
            max_steps: Some(15),
            bug: None,
            services: None,
            hosts: vec!["power".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("power", PowerHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<PowerTestAction>> {
        vec![
            Choice::exact(PowerTestAction::PublishBattery {
                present: true,
                percent: Some(84.0),
                charging: true,
                source: "ac".to_owned(),
            })
            .weight(2),
            Choice::exact(PowerTestAction::PublishBattery {
                present: true,
                percent: Some(15.0),
                charging: false,
                source: "battery".to_owned(),
            })
            .weight(2),
            Choice::exact(PowerTestAction::PublishBattery {
                present: true,
                percent: Some(50.0),
                charging: false,
                source: "ac".to_owned(),
            }),
            Choice::exact(PowerTestAction::PublishBattery {
                present: true,
                percent: Some(0.0),
                charging: false,
                source: "battery".to_owned(),
            }),
            Choice::exact(PowerTestAction::PublishBattery {
                present: true,
                percent: Some(100.0),
                charging: false,
                source: "ac".to_owned(),
            }),
            Choice::exact(PowerTestAction::PublishBattery {
                present: false,
                percent: None,
                charging: false,
                source: "ac".to_owned(),
            }),
            Choice::exact(PowerTestAction::ClickBar).weight(3),
            Choice::exact(PowerTestAction::SelectAwake {
                mode: AwakeMode::Off,
            })
            .weight(2),
            Choice::exact(PowerTestAction::SelectAwake {
                mode: AwakeMode::System,
            })
            .weight(2),
            Choice::exact(PowerTestAction::SelectAwake {
                mode: AwakeMode::Display,
            })
            .weight(2),
            Choice::exact(PowerTestAction::ClickPowerRow {
                action: PowerAction::Lock,
            }),
            Choice::exact(PowerTestAction::ClickPowerRow {
                action: PowerAction::Sleep,
            }),
            Choice::exact(PowerTestAction::ClickPowerRow {
                action: PowerAction::Restart,
            }),
            Choice::exact(PowerTestAction::ClickPowerRow {
                action: PowerAction::ShutDown,
            }),
            Choice::exact(PowerTestAction::EscapePanel),
            Choice::exact(PowerTestAction::SetEnabled { enabled: false }),
            Choice::exact(PowerTestAction::SetEnabled { enabled: true }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: PowerTestAction) -> Result<(), Failure> {
        w.send("power", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<PowerApp>("power");
        app.harness.check_plugin_invariants(POWER_ID, app.enabled)?;
        app.fake
            .check_invariants()
            .map_err(|v| Failure::assert("fake-invariants", v.to_string()))
    }
}
