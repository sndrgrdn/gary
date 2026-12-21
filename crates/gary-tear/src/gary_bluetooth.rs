//! Synchronous zero-wait Tear model for the built-in `gary.bluetooth` plugin.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gary_core::Event;
use gary_protocol::Request;
use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{
    BluetoothDevice, BluetoothNearbyDevice, BluetoothSnapshot, CapabilityName, Platform,
    SurfaceAddress, Topic, TopicCapability, TopicPayload, WallTime,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::plugin_harness::PluginHarness;
use crate::ui_check::{PANEL_SHADOW_PAD, VisualOpts};

const BT_ID: &str = "gary.bluetooth";
const BAR_TARGET: &str = "builtin.bar";
const PANEL_TARGET: &str = "gary.bluetooth:main";

static MATRIX_CHECKED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum BluetoothAction {
    PublishBluetooth {
        available: bool,
        permission: String,
        power: Option<bool>,
        devices: Vec<BluetoothDevice>,
        nearby: Vec<BluetoothNearbyDevice>,
    },
    ClickBar,
    TogglePower,
    ToggleDiscovery,
    ClickGrantAccess,
    EscapePanel,
    SetEnabled {
        enabled: bool,
    },
}

fn shell_config_json(enabled: bool) -> String {
    if enabled {
        format!(r#"{{ "enabled": ["{BT_ID}"], "bar": {{ "right": ["{BT_ID}"] }} }}"#)
    } else {
        r#"{ "enabled": [] }"#.to_owned()
    }
}

fn is_ready(snap: Option<&BluetoothSnapshot>) -> bool {
    snap.is_some_and(|s| s.available && s.permission == "allowed")
}

fn is_powered(snap: Option<&BluetoothSnapshot>) -> bool {
    is_ready(snap) && snap.is_some_and(|s| s.power == Some(true))
}

pub struct BluetoothApp {
    harness: PluginHarness,
    fake: Arc<FakePlatform>,
    enabled: bool,
    panel_open: bool,
    discovering: bool,
    snapshot: Option<BluetoothSnapshot>,
    last_feed: Option<BluetoothSnapshot>,
}

impl BluetoothApp {
    fn open() -> Result<Self, Failure> {
        let fake = Arc::new(FakePlatform::new());
        let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
        let harness =
            PluginHarness::boot("bt", &shell_config_json(true), platform, 4646, |_| Ok(()))?;
        let boot_snap = fake.bluetooth_snapshot();
        let mut app = Self {
            harness,
            fake,
            enabled: true,
            panel_open: false,
            discovering: false,
            snapshot: Some(boot_snap),
            last_feed: None,
        };
        if !MATRIX_CHECKED.load(Ordering::Relaxed) {
            app.check_visual_matrix()?;
            MATRIX_CHECKED.store(true, Ordering::Relaxed);
        }
        Ok(app)
    }

    fn check_visual_matrix(&mut self) -> Result<(), Failure> {
        let long_name = "Noise-Cancelling Wireless Studio Headphones Pro Edition";
        let allowed = [long_name];
        let opts = VisualOpts::panel(PANEL_SHADOW_PAD).allow_text_cut(&allowed);
        let states = [
            BluetoothSnapshot {
                available: true,
                permission: "allowed".to_owned(),
                power: Some(true),
                devices: vec![BluetoothDevice {
                    address: "aa-01".to_owned(),
                    name: Some(long_name.to_owned()),
                    connected: true,
                    battery: Some(100),
                }],
                nearby: vec![BluetoothNearbyDevice {
                    address: "bb-02".to_owned(),
                    name: Some("Magic Trackpad".to_owned()),
                }],
                missing: Vec::new(),
            },
            BluetoothSnapshot {
                available: true,
                permission: "allowed".to_owned(),
                power: Some(false),
                devices: Vec::new(),
                nearby: Vec::new(),
                missing: Vec::new(),
            },
            BluetoothSnapshot {
                available: true,
                permission: "denied".to_owned(),
                power: None,
                devices: Vec::new(),
                nearby: Vec::new(),
                missing: Vec::new(),
            },
        ];
        for (idx, snap) in states.into_iter().enumerate() {
            self.publish_bluetooth(snap)?;
            let elements = self
                .harness
                .check_bar_and_panel_visuals(BT_ID, Some("main"), &opts)?;
            if idx == 0 {
                let header_y = elements
                    .iter()
                    .find(|e| !e.exiting && e.text.as_deref() == Some("Bluetooth"))
                    .map(|e| e.rect[1] + e.rect[3])
                    .ok_or_else(|| {
                        Failure::assert(
                            "bluetooth-header-missing",
                            "missing \"Bluetooth\" header text element",
                        )
                    })?;
                let devices_y = elements
                    .iter()
                    .find(|e| !e.exiting && e.text.as_deref() == Some("Devices"))
                    .map(|e| e.rect[1])
                    .ok_or_else(|| {
                        Failure::assert(
                            "bluetooth-devices-missing",
                            "missing \"Devices\" section label element",
                        )
                    })?;
                let has_hairline = elements.iter().any(|e| {
                    !e.exiting
                        && (e.rect[3] - 1.0).abs() <= 0.5
                        && e.rect[1] >= header_y - 1.0
                        && e.rect[1] <= devices_y + 1.0
                });
                if !has_hairline {
                    return Err(Failure::assert(
                        "bluetooth-header-hairline-missing",
                        format!(
                            "expected hairline between Bluetooth ({header_y:.1}) and Devices ({devices_y:.1})"
                        ),
                    ));
                }
            }
        }
        if let Some(boot) = self.snapshot.clone() {
            self.publish_bluetooth(boot)?;
        }
        drop(self.fake.take_mutations());
        Ok(())
    }

    fn apply_feed_refresh(&mut self) {
        let refreshed = self.fake.bluetooth_snapshot();
        if self.last_feed.as_ref() != Some(&refreshed) {
            self.last_feed = Some(refreshed.clone());
            self.snapshot = Some(refreshed);
        }
    }

    fn publish_bluetooth(&mut self, snap: BluetoothSnapshot) -> Result<(), Failure> {
        let tc = TopicCapability::try_new(CapabilityName::Bluetooth)
            .ok_or_else(|| Failure::assert("bt-cap", "bluetooth capability has no topic"))?;
        self.harness.now_ms += 10;
        let now = self.harness.now();
        self.harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::Bluetooth(Arc::new(snap)),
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
            .any(|el| el.get("label").and_then(Value::as_str) == Some("Bluetooth"));
        if has_pill != self.enabled {
            return Err(Failure::mismatch("bar-pill", self.enabled, has_pill));
        }
        Ok(())
    }

    fn assert_panel_matches(&mut self) -> Result<(), Failure> {
        if !self.enabled || !self.panel_open {
            return Ok(());
        }
        let elements = self.harness.surface_elements(PANEL_TARGET)?;
        let has_header = elements
            .iter()
            .any(|el| el.get("text").and_then(Value::as_str) == Some("Bluetooth"));
        if !has_header {
            return Err(Failure::assert(
                "missing-panel-header",
                "expected 'Bluetooth' header in panel",
            ));
        }
        let has_switch = elements
            .iter()
            .any(|el| el.get("label").and_then(Value::as_str) == Some("Bluetooth power"));
        if !has_switch {
            return Err(Failure::assert(
                "missing-power-switch",
                "expected 'Bluetooth power' switch in panel",
            ));
        }
        if !is_ready(self.snapshot.as_ref()) {
            let has_grant = elements
                .iter()
                .any(|el| el.get("label").and_then(Value::as_str) == Some("Grant access"));
            if !has_grant {
                return Err(Failure::assert(
                    "missing-grant-access",
                    "expected 'Grant access' action when unavailable or denied",
                ));
            }
            return Ok(());
        }
        if !is_powered(self.snapshot.as_ref()) {
            let has_off = elements
                .iter()
                .any(|el| el.get("text").and_then(Value::as_str) == Some("Bluetooth is off"));
            if !has_off {
                return Err(Failure::assert(
                    "missing-off-state",
                    "expected 'Bluetooth is off' empty state",
                ));
            }
            return Ok(());
        }
        let disc_label = if self.discovering {
            "Stop discovery"
        } else {
            "Discover devices"
        };
        let has_disc = elements
            .iter()
            .any(|el| el.get("label").and_then(Value::as_str) == Some(disc_label));
        if !has_disc {
            return Err(Failure::assert(
                "missing-discovery-btn",
                format!("expected {disc_label:?} button in panel"),
            ));
        }
        if let Some(snap) = self.snapshot.as_ref() {
            for dev in &snap.devices {
                let expected = dev
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&dev.address);
                let has_row = elements
                    .iter()
                    .any(|el| el.get("label").and_then(Value::as_str) == Some(expected));
                if !has_row {
                    return Err(Failure::assert(
                        "missing-device-row",
                        format!("expected device row {expected:?}"),
                    ));
                }
            }
        }
        Ok(())
    }

    fn check_discover_stopped(&self, mutations: &[FakeMutation]) -> Result<(), Failure> {
        let stopped = mutations.iter().any(|m| {
            matches!(
                m,
                FakeMutation::BluetoothDiscover(holder, false) if holder == BT_ID
            )
        });
        if !stopped {
            return Err(Failure::assert(
                "missing-discover-stop",
                format!("expected BluetoothDiscover({BT_ID}, false), got {mutations:?}"),
            ));
        }
        Ok(())
    }

    fn apply(&mut self, action: BluetoothAction) -> Result<Value, Failure> {
        match action {
            BluetoothAction::PublishBluetooth {
                available,
                permission,
                power,
                devices,
                nearby,
            } => {
                let _ignored = self.fake.take_mutations();
                let snap = BluetoothSnapshot {
                    available,
                    permission,
                    power,
                    devices,
                    nearby,
                    missing: Vec::new(),
                };
                let was_discovering = self.discovering;
                let powered = is_powered(Some(&snap));
                self.snapshot = Some(snap.clone());
                self.publish_bluetooth(snap)?;
                let mutations = self.fake.take_mutations();
                if self.enabled && was_discovering && !powered {
                    self.check_discover_stopped(&mutations)?;
                    self.discovering = false;
                }
                self.assert_bar_matches()?;
                self.assert_panel_matches()?;
                Ok(json!({ "powered": powered }))
            }
            BluetoothAction::ClickBar => {
                let _ignored = self.fake.take_mutations();
                let res = self.harness.click(BAR_TARGET, "Bluetooth".to_owned())?;
                if self.enabled {
                    let was_open = self.panel_open;
                    self.panel_open = !was_open;
                    if was_open && self.discovering {
                        let mutations = self.fake.take_mutations();
                        self.check_discover_stopped(&mutations)?;
                        self.discovering = false;
                    }
                    self.assert_panel_matches()?;
                }
                Ok(res)
            }
            BluetoothAction::TogglePower => {
                let _ignored = self.fake.take_mutations();
                let res = self
                    .harness
                    .click(PANEL_TARGET, "Bluetooth power".to_owned())?;
                let mutations = self.fake.take_mutations();
                if self.enabled && is_ready(self.snapshot.as_ref()) {
                    let next_power = !is_powered(self.snapshot.as_ref());
                    let saw = mutations.iter().any(
                        |m| matches!(m, FakeMutation::SetBluetoothPower(p) if *p == next_power),
                    );
                    if !saw {
                        return Err(Failure::assert(
                            "missing-power-mutation",
                            format!("expected SetBluetoothPower({next_power}), got {mutations:?}"),
                        ));
                    }
                    if !next_power && self.discovering {
                        self.check_discover_stopped(&mutations)?;
                        self.discovering = false;
                    }
                    self.apply_feed_refresh();
                    if !is_powered(self.snapshot.as_ref()) {
                        self.discovering = false;
                    }
                    self.assert_panel_matches()?;
                } else if mutations
                    .iter()
                    .any(|m| matches!(m, FakeMutation::SetBluetoothPower(_)))
                {
                    return Err(Failure::assert(
                        "unexpected-power-mutation",
                        format!("did not expect SetBluetoothPower, got {mutations:?}"),
                    ));
                }
                Ok(res)
            }
            BluetoothAction::ToggleDiscovery => {
                let _ignored = self.fake.take_mutations();
                let label = if self.discovering {
                    "Stop discovery"
                } else {
                    "Discover devices"
                };
                let res = self.harness.click(PANEL_TARGET, label.to_owned())?;
                let mutations = self.fake.take_mutations();
                if self.enabled && is_powered(self.snapshot.as_ref()) {
                    let next = !self.discovering;
                    let saw = mutations.iter().any(|m| {
                        matches!(
                            m,
                            FakeMutation::BluetoothDiscover(holder, on)
                                if holder == BT_ID && *on == next
                        )
                    });
                    if !saw {
                        return Err(Failure::assert(
                            "missing-discover-mutation",
                            format!(
                                "expected BluetoothDiscover({BT_ID}, {next}), got {mutations:?}"
                            ),
                        ));
                    }
                    self.apply_feed_refresh();
                    if next && !is_powered(self.snapshot.as_ref()) {
                        self.check_discover_stopped(&mutations)?;
                        self.discovering = false;
                    } else {
                        self.discovering = next;
                    }
                    self.assert_panel_matches()?;
                }
                Ok(res)
            }
            BluetoothAction::ClickGrantAccess => {
                let res = self
                    .harness
                    .click(PANEL_TARGET, "Grant access".to_owned())?;
                if self.enabled && !is_ready(self.snapshot.as_ref()) {
                    self.apply_feed_refresh();
                    if !is_powered(self.snapshot.as_ref()) {
                        self.discovering = false;
                    }
                    self.assert_panel_matches()?;
                }
                Ok(res)
            }
            BluetoothAction::EscapePanel => {
                let _ignored = self.fake.take_mutations();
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
                    if self.discovering {
                        let mutations = self.fake.take_mutations();
                        self.check_discover_stopped(&mutations)?;
                        self.discovering = false;
                    }
                    self.panel_open = false;
                }
                Ok(res)
            }
            BluetoothAction::SetEnabled { enabled } => {
                self.enabled = enabled;
                if !enabled {
                    self.panel_open = false;
                    self.discovering = false;
                    self.last_feed = None;
                }
                self.harness.reload_config(&shell_config_json(enabled))?;
                if enabled && let Some(snap) = self.snapshot.clone() {
                    self.publish_bluetooth(snap)?;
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

struct BluetoothHost;

impl Host for BluetoothHost {
    type App = BluetoothApp;
    type Action = BluetoothAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<BluetoothApp, Failure> {
        BluetoothApp::open()
    }

    fn act(
        &self,
        app: &mut BluetoothApp,
        action: BluetoothAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &BluetoothApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "enabled": app.enabled,
            "panelOpen": app.panel_open,
            "discovering": app.discovering,
            "powered": is_powered(app.snapshot.as_ref()),
        }))
    }
}

pub struct GaryBluetoothTest;

impl Test for GaryBluetoothTest {
    type State = ();
    type Action = BluetoothAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-bluetooth".to_owned(),
            description: Some(
                "gary.bluetooth menu bar item and panel: synchronous topic updates, power toggle, access gate, discovery toggle, panel close cleanup, enable/disable"
                    .to_owned(),
            ),
            max_steps: Some(15),
            bug: None,
            services: None,
            hosts: vec!["bt".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("bt", BluetoothHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<BluetoothAction>> {
        vec![
            Choice::exact(BluetoothAction::PublishBluetooth {
                available: true,
                permission: "allowed".to_owned(),
                power: Some(true),
                devices: vec![BluetoothDevice {
                    address: "aa-bb-cc-dd-ee-ff".to_owned(),
                    name: Some("AirPods Pro".to_owned()),
                    connected: true,
                    battery: Some(85),
                }],
                nearby: vec![BluetoothNearbyDevice {
                    address: "11-22-33-44-55-66".to_owned(),
                    name: Some("Magic Trackpad".to_owned()),
                }],
            })
            .weight(3),
            Choice::exact(BluetoothAction::PublishBluetooth {
                available: true,
                permission: "allowed".to_owned(),
                power: Some(false),
                devices: Vec::new(),
                nearby: Vec::new(),
            })
            .weight(2),
            Choice::exact(BluetoothAction::PublishBluetooth {
                available: true,
                permission: "denied".to_owned(),
                power: None,
                devices: Vec::new(),
                nearby: Vec::new(),
            }),
            Choice::exact(BluetoothAction::PublishBluetooth {
                available: false,
                permission: "notDetermined".to_owned(),
                power: None,
                devices: Vec::new(),
                nearby: Vec::new(),
            }),
            Choice::exact(BluetoothAction::ClickBar).weight(3),
            Choice::exact(BluetoothAction::TogglePower).weight(3),
            Choice::exact(BluetoothAction::ToggleDiscovery).weight(2),
            Choice::exact(BluetoothAction::ClickGrantAccess),
            Choice::exact(BluetoothAction::EscapePanel),
            Choice::exact(BluetoothAction::SetEnabled { enabled: false }),
            Choice::exact(BluetoothAction::SetEnabled { enabled: true }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: BluetoothAction) -> Result<(), Failure> {
        w.send("bt", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<BluetoothApp>("bt");
        app.harness.check_plugin_invariants(BT_ID, app.enabled)
    }
}
