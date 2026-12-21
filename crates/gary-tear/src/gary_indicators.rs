//! Synchronous zero-wait Tear model for the built-in `gary.indicators` plugin.

use std::sync::Arc;

use gary_core::Event;
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    AudioMicUser, AudioSnapshot, CapabilityName, FocusSnapshot, Platform, Topic, TopicCapability,
    TopicPayload, WallTime,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::plugin_harness::PluginHarness;

const INDICATORS_ID: &str = "gary.indicators";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum IndicatorsAction {
    Focus {
        available: bool,
        active: bool,
        mode: Option<String>,
        name: Option<String>,
    },
    Mic {
        users: Vec<AudioMicUser>,
    },
    Enabled {
        enabled: bool,
    },
}

fn shell_config_json(enabled: bool) -> String {
    if enabled {
        format!(
            r#"{{ "enabled": ["{INDICATORS_ID}"], "bar": {{ "right": ["{INDICATORS_ID}"] }} }}"#
        )
    } else {
        r#"{ "enabled": [] }"#.to_owned()
    }
}

pub struct IndicatorsApp {
    harness: PluginHarness,
    enabled: bool,
    focus: Option<FocusSnapshot>,
    audio: Option<AudioSnapshot>,
}

impl IndicatorsApp {
    fn open() -> Result<Self, Failure> {
        let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
        let harness = PluginHarness::boot(
            "indicators",
            &shell_config_json(true),
            platform,
            4444,
            |_| Ok(()),
        )?;
        Ok(Self {
            harness,
            enabled: true,
            focus: None,
            audio: None,
        })
    }

    fn focus_active(&self) -> bool {
        self.focus.as_ref().is_some_and(|f| f.active)
    }

    fn mic_active(&self) -> bool {
        self.audio
            .as_ref()
            .is_some_and(|a| !a.microphone.is_empty())
    }

    fn publish_topic(&mut self, cap: CapabilityName, value: TopicPayload) -> Result<(), Failure> {
        let tc = TopicCapability::try_new(cap)
            .ok_or_else(|| Failure::assert("topic-cap", format!("{cap:?} has no topic")))?;
        self.harness.now_ms += 10;
        let now = self.harness.now();
        self.harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value,
            },
        );
        self.harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
        Ok(())
    }

    fn assert_bar_matches(&mut self) -> Result<(), Failure> {
        let elements = self.harness.bar_elements()?;
        let pills: Vec<(usize, &Value)> = elements
            .iter()
            .enumerate()
            .filter(|(_, el)| el.get("label").and_then(Value::as_str) == Some("Indicators"))
            .collect();

        let focus_active = self.focus_active();
        let mic_active = self.mic_active();
        let expect_pill = self.enabled && (focus_active || mic_active);
        let expect_count = usize::from(expect_pill);
        if pills.len() != expect_count {
            return Err(Failure::mismatch(
                "indicators-pill-count",
                expect_count,
                pills.len(),
            ));
        }
        let Some((pill_idx, _)) = pills.first() else {
            return Ok(());
        };
        let expected_icons = usize::from(focus_active) + usize::from(mic_active);
        let actual_icons = elements
            .iter()
            .filter(|el| el.get("parent").and_then(Value::as_u64) == Some(*pill_idx as u64))
            .count();
        if actual_icons != expected_icons {
            return Err(Failure::mismatch(
                "indicators-icon-count",
                expected_icons,
                actual_icons,
            ));
        }
        Ok(())
    }

    fn apply(&mut self, action: IndicatorsAction) -> Result<Value, Failure> {
        match action {
            IndicatorsAction::Focus {
                available,
                active,
                mode,
                name,
            } => {
                let snap = FocusSnapshot {
                    available,
                    active,
                    mode,
                    name,
                };
                self.focus = Some(snap.clone());
                self.publish_topic(CapabilityName::Focus, TopicPayload::Focus(Arc::new(snap)))?;
                self.assert_bar_matches()?;
                Ok(json!({ "focusActive": active }))
            }
            IndicatorsAction::Mic { users } => {
                let count = users.len();
                let snap = AudioSnapshot {
                    microphone: users,
                    ..AudioSnapshot::default()
                };
                self.audio = Some(snap.clone());
                self.publish_topic(CapabilityName::Audio, TopicPayload::Audio(Arc::new(snap)))?;
                self.assert_bar_matches()?;
                Ok(json!({ "micUsers": count }))
            }
            IndicatorsAction::Enabled { enabled } => {
                self.enabled = enabled;
                self.harness.reload_config(&shell_config_json(enabled))?;
                if enabled {
                    if let Some(focus) = self.focus.clone() {
                        self.publish_topic(
                            CapabilityName::Focus,
                            TopicPayload::Focus(Arc::new(focus)),
                        )?;
                    }
                    if let Some(audio) = self.audio.clone() {
                        self.publish_topic(
                            CapabilityName::Audio,
                            TopicPayload::Audio(Arc::new(audio)),
                        )?;
                    }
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

struct IndicatorsHost;

impl Host for IndicatorsHost {
    type App = IndicatorsApp;
    type Action = IndicatorsAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<IndicatorsApp, Failure> {
        IndicatorsApp::open()
    }

    fn act(
        &self,
        app: &mut IndicatorsApp,
        action: IndicatorsAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &IndicatorsApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "enabled": app.enabled,
            "focusActive": app.focus_active(),
            "micActive": app.mic_active(),
        }))
    }
}

pub struct GaryIndicatorsTest;

impl Test for GaryIndicatorsTest {
    type State = ();
    type Action = IndicatorsAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-indicators".to_owned(),
            description: Some(
                "gary.indicators menu bar plugin: synchronous Focus and Audio topic updates, visibility gating, icon count, enable/disable"
                    .to_owned(),
            ),
            max_steps: Some(12),
            bug: None,
            services: None,
            hosts: vec!["indicators".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("indicators", IndicatorsHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<IndicatorsAction>> {
        vec![
            Choice::exact(IndicatorsAction::Focus {
                available: true,
                active: true,
                mode: Some("com.apple.donotdisturb.mode.default".to_owned()),
                name: Some("Do Not Disturb".to_owned()),
            })
            .weight(3),
            Choice::exact(IndicatorsAction::Focus {
                available: true,
                active: false,
                mode: None,
                name: None,
            })
            .weight(2),
            Choice::exact(IndicatorsAction::Focus {
                available: false,
                active: false,
                mode: None,
                name: None,
            }),
            Choice::exact(IndicatorsAction::Mic {
                users: vec![AudioMicUser {
                    pid: 1001,
                    app: Some("Zoom".to_owned()),
                    bundle_id: Some("us.zoom.xos".to_owned()),
                }],
            })
            .weight(3),
            Choice::exact(IndicatorsAction::Mic {
                users: vec![
                    AudioMicUser {
                        pid: 1001,
                        app: Some("Zoom".to_owned()),
                        bundle_id: Some("us.zoom.xos".to_owned()),
                    },
                    AudioMicUser {
                        pid: 2002,
                        app: Some("OBS".to_owned()),
                        bundle_id: None,
                    },
                ],
            }),
            Choice::exact(IndicatorsAction::Mic { users: Vec::new() }).weight(2),
            Choice::exact(IndicatorsAction::Enabled { enabled: false }),
            Choice::exact(IndicatorsAction::Enabled { enabled: true }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: IndicatorsAction) -> Result<(), Failure> {
        w.send("indicators", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<IndicatorsApp>("indicators");
        app.harness
            .check_plugin_invariants(INDICATORS_ID, app.enabled)
    }
}
