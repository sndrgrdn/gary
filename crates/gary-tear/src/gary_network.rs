//! Synchronous zero-wait Tear model for the built-in `gary.network` plugin.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gary_core::Event;
use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{
    CapabilityName, Platform, Topic, TopicCapability, TopicPayload, WallTime, WifiNetwork,
    WifiSnapshot,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::plugin_harness::PluginHarness;
use crate::ui_check::{PANEL_SHADOW_PAD, VisualOpts};

const NETWORK_ID: &str = "gary.network";
const BAR_TARGET: &str = "builtin.bar";
const PANEL_TARGET: &str = "gary.network:main";

static MATRIX_CHECKED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum NetworkAction {
    PublishWifi {
        available: bool,
        powered: bool,
        connected: bool,
        ssid: Option<String>,
        rssi: Option<i32>,
        channel: Option<i32>,
        location: String,
    },
    ClickBar,
    ClickPowerSwitch,
    ClickGrantLocation,
    SetEnabled {
        enabled: bool,
    },
}

fn trimmed_non_empty(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|s| !s.is_empty())
}

fn needs_location(snap: &WifiSnapshot) -> bool {
    let any_visible = trimmed_non_empty(snap.ssid.as_deref()).is_some()
        || snap.networks.as_deref().is_some_and(|nets| {
            nets.iter()
                .any(|n| trimmed_non_empty(n.ssid.as_deref()).is_some())
        });
    snap.location != "authorized" && !any_visible
}

fn shell_config_json(enabled: bool) -> String {
    if enabled {
        format!(r#"{{ "enabled": ["{NETWORK_ID}"], "bar": {{ "right": ["{NETWORK_ID}"] }} }}"#)
    } else {
        r#"{ "enabled": [] }"#.to_owned()
    }
}

pub struct NetworkApp {
    harness: PluginHarness,
    fake: Arc<FakePlatform>,
    enabled: bool,
    panel_open: bool,
    wifi: Option<WifiSnapshot>,
}

impl NetworkApp {
    fn open() -> Result<Self, Failure> {
        let fake = Arc::new(FakePlatform::new());
        let initial_wifi = fake.wifi_snapshot();
        let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
        let harness =
            PluginHarness::boot("network", &shell_config_json(true), platform, 4646, |_| {
                Ok(())
            })?;
        let mut app = Self {
            harness,
            fake,
            enabled: true,
            panel_open: false,
            wifi: Some(initial_wifi),
        };
        app.prime_feeds();
        if !MATRIX_CHECKED.load(Ordering::Relaxed) {
            app.check_visual_matrix()?;
            MATRIX_CHECKED.store(true, Ordering::Relaxed);
        }
        Ok(app)
    }

    fn check_visual_matrix(&mut self) -> Result<(), Failure> {
        let long_ssid = "ABCDEFGHIJKLMNOPQRSTUVWXYZ012345";
        let allowed = [long_ssid];
        let opts = VisualOpts::panel(PANEL_SHADOW_PAD).allow_text_cut(&allowed);
        let states = [
            WifiSnapshot {
                powered: true,
                power: Some(true),
                available: true,
                location: "authorized".to_owned(),
                connected: true,
                ssid: Some(long_ssid.to_owned()),
                rssi: Some(-42),
                channel: Some(36),
                networks: Some(vec![
                    WifiNetwork {
                        ssid: Some(long_ssid.to_owned()),
                        bssid: None,
                        rssi: -42,
                        noise: -90,
                        channel: Some(36),
                        secure: true,
                        known: true,
                    },
                    WifiNetwork {
                        ssid: Some("OpenGuest".to_owned()),
                        bssid: None,
                        rssi: -68,
                        noise: -90,
                        channel: Some(6),
                        secure: false,
                        known: false,
                    },
                ]),
                ..WifiSnapshot::default()
            },
            WifiSnapshot {
                powered: true,
                power: Some(true),
                available: true,
                location: "denied".to_owned(),
                connected: false,
                ..WifiSnapshot::default()
            },
            WifiSnapshot {
                powered: false,
                power: Some(false),
                available: true,
                location: "authorized".to_owned(),
                ..WifiSnapshot::default()
            },
        ];
        for snap in states {
            self.publish_wifi(snap)?;
            let _ = self
                .harness
                .check_bar_and_panel_visuals(NETWORK_ID, Some("main"), &opts)?;
        }
        if let Some(init) = self.wifi.clone() {
            self.publish_wifi(init)?;
        }
        drop(self.fake.take_mutations());
        Ok(())
    }

    fn prime_feeds(&mut self) {
        self.harness.now_ms += 10;
        let now = self.harness.now();
        let _ignored = self.harness.driver_mut().tick_feeds(now, WallTime::EPOCH);
        self.harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
    }

    fn is_available(&self) -> bool {
        self.wifi.as_ref().is_some_and(|w| w.available)
    }

    fn is_powered(&self) -> bool {
        self.wifi
            .as_ref()
            .is_some_and(|w| w.power.unwrap_or(w.powered))
    }

    fn publish_wifi(&mut self, snap: WifiSnapshot) -> Result<(), Failure> {
        let tc = TopicCapability::try_new(CapabilityName::WiFi)
            .ok_or_else(|| Failure::assert("wifi-cap", "wifi capability has no topic"))?;
        self.harness.now_ms += 10;
        let now = self.harness.now();
        self.harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::Wifi(Arc::new(snap)),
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
            .any(|el| el.get("label").and_then(Value::as_str) == Some("Network"));
        if has_pill != self.enabled {
            return Err(Failure::mismatch(
                "network-bar-pill",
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
        let has_text = |needle: &str| {
            elements
                .iter()
                .any(|el| el.get("text").and_then(Value::as_str) == Some(needle))
        };
        let has_label = |needle: &str| {
            elements
                .iter()
                .any(|el| el.get("label").and_then(Value::as_str) == Some(needle))
        };

        if !has_text("Wi-Fi") {
            return Err(Failure::assert("missing-header", "expected 'Wi-Fi' header"));
        }
        if !has_label("Wi-Fi power") {
            return Err(Failure::assert(
                "missing-power-switch",
                "expected 'Wi-Fi power' switch",
            ));
        }
        match self.wifi.as_ref().filter(|w| w.available) {
            None => {
                if !has_text("Wi-Fi unavailable") {
                    return Err(Failure::assert(
                        "missing-unavailable",
                        "expected 'Wi-Fi unavailable' empty state",
                    ));
                }
            }
            Some(snap) if !snap.power.unwrap_or(snap.powered) => {
                if !has_text("Wi-Fi is off") {
                    return Err(Failure::assert(
                        "missing-off-state",
                        "expected 'Wi-Fi is off' empty state",
                    ));
                }
            }
            Some(snap) => {
                let expect_location = needs_location(snap);
                if has_label("Grant location access") != expect_location {
                    return Err(Failure::mismatch(
                        "location-action-visibility",
                        expect_location,
                        has_label("Grant location access"),
                    ));
                }
                if !has_label("Scan") {
                    return Err(Failure::assert("missing-scan", "expected 'Scan' button"));
                }
                if let Some(ssid) = trimmed_non_empty(snap.ssid.as_deref())
                    && !has_text(ssid)
                {
                    return Err(Failure::assert(
                        "missing-current-ssid",
                        format!("expected SSID {ssid:?} in panel"),
                    ));
                }
            }
        }
        Ok(())
    }

    fn apply(&mut self, action: NetworkAction) -> Result<Value, Failure> {
        match action {
            NetworkAction::PublishWifi {
                available,
                powered,
                connected,
                ssid,
                rssi,
                channel,
                location,
            } => {
                let snap = WifiSnapshot {
                    powered,
                    power: Some(powered),
                    available,
                    location,
                    connected,
                    ssid,
                    rssi,
                    channel,
                    ..WifiSnapshot::default()
                };
                self.wifi = Some(snap.clone());
                self.publish_wifi(snap)?;
                self.assert_bar_matches()?;
                self.assert_panel_matches()?;
                Ok(json!({ "available": available, "powered": powered }))
            }
            NetworkAction::ClickBar => {
                let res = self.harness.click(BAR_TARGET, "Network".to_owned())?;
                if self.enabled {
                    self.panel_open = !self.panel_open;
                    self.assert_panel_matches()?;
                }
                Ok(res)
            }
            NetworkAction::ClickPowerSwitch => {
                let _ignored = self.fake.take_mutations();
                let res = self.harness.click(PANEL_TARGET, "Wi-Fi power".to_owned())?;
                let mutations = self.fake.take_mutations();
                if self.enabled && self.is_available() {
                    let expected = !self.is_powered();
                    let saw = mutations
                        .iter()
                        .any(|m| matches!(m, FakeMutation::WifiSetPower(v) if *v == expected));
                    if !saw {
                        return Err(Failure::assert(
                            "missing-wifi-power-mutation",
                            format!("expected WifiSetPower({expected}), got {mutations:?}"),
                        ));
                    }
                } else if mutations
                    .iter()
                    .any(|m| matches!(m, FakeMutation::WifiSetPower(_)))
                {
                    return Err(Failure::assert(
                        "unexpected-wifi-power-mutation",
                        format!("unexpected WifiSetPower mutation: {mutations:?}"),
                    ));
                }
                Ok(res)
            }
            NetworkAction::ClickGrantLocation => {
                let _ignored = self.fake.take_mutations();
                let res = self
                    .harness
                    .click(PANEL_TARGET, "Grant location access".to_owned())?;
                let mutations = self.fake.take_mutations();
                let expect_location = self.enabled
                    && self.is_available()
                    && self.is_powered()
                    && self.wifi.as_ref().is_some_and(needs_location);
                let saw = mutations
                    .iter()
                    .any(|m| matches!(m, FakeMutation::WifiRequestLocation));
                if expect_location && !saw {
                    return Err(Failure::assert(
                        "missing-wifi-request-location-mutation",
                        format!("expected WifiRequestLocation, got {mutations:?}"),
                    ));
                }
                if !expect_location && saw {
                    return Err(Failure::assert(
                        "unexpected-wifi-request-location-mutation",
                        format!("unexpected WifiRequestLocation mutation: {mutations:?}"),
                    ));
                }
                Ok(res)
            }
            NetworkAction::SetEnabled { enabled } => {
                self.enabled = enabled;
                if !enabled {
                    self.panel_open = false;
                }
                self.harness.reload_config(&shell_config_json(enabled))?;
                if enabled {
                    self.prime_feeds();
                    if let Some(snap) = self.wifi.clone() {
                        self.publish_wifi(snap)?;
                    }
                } else {
                    let now = self.harness.now();
                    self.harness
                        .driver_mut()
                        .flush_plugin_events(now, WallTime::EPOCH);
                }
                self.assert_bar_matches()?;
                self.assert_panel_matches()?;
                Ok(json!({ "enabled": enabled }))
            }
        }
    }
}

struct NetworkHost;

impl Host for NetworkHost {
    type App = NetworkApp;
    type Action = NetworkAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<NetworkApp, Failure> {
        NetworkApp::open()
    }

    fn act(
        &self,
        app: &mut NetworkApp,
        action: NetworkAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &NetworkApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "enabled": app.enabled,
            "panelOpen": app.panel_open,
            "available": app.is_available(),
            "powered": app.is_powered(),
        }))
    }
}

pub struct GaryNetworkTest;

impl Test for GaryNetworkTest {
    type State = ();
    type Action = NetworkAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-network".to_owned(),
            description: Some(
                "gary.network plugin: synchronous WiFi topic updates, power toggle mutation on FakePlatform, panel state, location action, enable/disable"
                    .to_owned(),
            ),
            max_steps: Some(15),
            bug: None,
            services: None,
            hosts: vec!["network".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("network", NetworkHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<NetworkAction>> {
        vec![
            Choice::exact(NetworkAction::PublishWifi {
                available: true,
                powered: true,
                connected: true,
                ssid: Some("GaryLab".to_owned()),
                rssi: Some(-42),
                channel: Some(36),
                location: "authorized".to_owned(),
            })
            .weight(3),
            Choice::exact(NetworkAction::PublishWifi {
                available: true,
                powered: true,
                connected: false,
                ssid: None,
                rssi: None,
                channel: None,
                location: "notDetermined".to_owned(),
            })
            .weight(2),
            Choice::exact(NetworkAction::PublishWifi {
                available: true,
                powered: true,
                connected: true,
                ssid: Some("GaryNet".to_owned()),
                rssi: Some(-48),
                channel: Some(36),
                location: "notDetermined".to_owned(),
            })
            .weight(2),
            Choice::exact(NetworkAction::PublishWifi {
                available: true,
                powered: true,
                connected: false,
                ssid: None,
                rssi: None,
                channel: None,
                location: "denied".to_owned(),
            })
            .weight(2),
            Choice::exact(NetworkAction::PublishWifi {
                available: true,
                powered: false,
                connected: false,
                ssid: None,
                rssi: None,
                channel: None,
                location: "authorized".to_owned(),
            })
            .weight(2),
            Choice::exact(NetworkAction::PublishWifi {
                available: false,
                powered: false,
                connected: false,
                ssid: None,
                rssi: None,
                channel: None,
                location: "notDetermined".to_owned(),
            }),
            Choice::exact(NetworkAction::ClickBar).weight(3),
            Choice::exact(NetworkAction::ClickPowerSwitch).weight(3),
            Choice::exact(NetworkAction::ClickGrantLocation).weight(2),
            Choice::exact(NetworkAction::SetEnabled { enabled: false }),
            Choice::exact(NetworkAction::SetEnabled { enabled: true }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: NetworkAction) -> Result<(), Failure> {
        w.send("network", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<NetworkApp>("network");
        app.harness.check_plugin_invariants(NETWORK_ID, app.enabled)
    }
}
