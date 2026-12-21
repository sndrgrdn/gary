//! Synchronous zero-wait Tear model for the built-in `gary.indicators` plugin.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gary_core::Event;
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    AudioMicUser, AudioSnapshot, AwakeMode, CapabilityName, FocusSnapshot, Platform, Topic,
    TopicCapability, TopicPayload, WallTime,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::plugin_harness::PluginHarness;
use crate::ui_check::VisualOpts;

const INDICATORS_ID: &str = "gary.indicators";
const POWER_ID: &str = "gary.power";
const BAR_TARGET: &str = "builtin.bar";
const POWER_PANEL_TARGET: &str = "gary.power:main";

static MATRIX_CHECKED: AtomicBool = AtomicBool::new(false);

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
    SelectAwake {
        mode: AwakeMode,
    },
    Enabled {
        enabled: bool,
    },
    PowerEnabled {
        enabled: bool,
    },
}

fn awake_label(mode: AwakeMode) -> &'static str {
    match mode {
        AwakeMode::Off => "Off",
        AwakeMode::System => "System",
        AwakeMode::Display => "Display",
    }
}

fn shell_config_json(indicators_enabled: bool, power_enabled: bool) -> String {
    let mut enabled = Vec::new();
    if indicators_enabled {
        enabled.push(format!(r#""{INDICATORS_ID}""#));
    }
    if power_enabled {
        enabled.push(format!(r#""{POWER_ID}""#));
    }
    let list = enabled.join(", ");
    format!(r#"{{ "enabled": [{list}], "bar": {{ "right": [{list}] }} }}"#)
}

pub struct IndicatorsApp {
    harness: PluginHarness,
    fake: Arc<FakePlatform>,
    enabled: bool,
    power_enabled: bool,
    power_panel_open: bool,
    awake: AwakeMode,
    focus: Option<FocusSnapshot>,
    audio: Option<AudioSnapshot>,
}

fn check_visual_matrix() -> Result<(), Failure> {
    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
    let mut harness = PluginHarness::boot(
        "ind-mx",
        &shell_config_json(true, true),
        platform,
        4445,
        |_| Ok(()),
    )?;
    let empty_opts = VisualOpts::bar().allow_empty(true);
    let _ = harness.check_bar_and_panel_visuals(INDICATORS_ID, None, &empty_opts)?;

    let focus_tc = TopicCapability::try_new(CapabilityName::Focus)
        .ok_or_else(|| Failure::assert("topic-cap", "Focus has no topic"))?;
    let audio_tc = TopicCapability::try_new(CapabilityName::Audio)
        .ok_or_else(|| Failure::assert("topic-cap", "Audio has no topic"))?;
    let bar_opts = VisualOpts::bar();

    let push = |h: &mut PluginHarness, tc: TopicCapability, payload: TopicPayload| {
        h.now_ms += 10;
        let now = h.now();
        h.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: payload,
            },
        );
        h.driver_mut().flush_plugin_events(now, WallTime::EPOCH);
    };

    // Focus only
    push(
        &mut harness,
        focus_tc,
        TopicPayload::Focus(Arc::new(FocusSnapshot {
            available: true,
            active: true,
            mode: Some("com.apple.donotdisturb.mode.default".to_owned()),
            name: Some("Do Not Disturb".to_owned()),
        })),
    );
    let _ = harness.check_bar_and_panel_visuals(INDICATORS_ID, None, &bar_opts)?;

    // Focus + >2 mic users
    push(
        &mut harness,
        audio_tc,
        TopicPayload::Audio(Arc::new(AudioSnapshot {
            microphone: vec![
                AudioMicUser {
                    pid: 1001,
                    app: Some("Zoom".to_owned()),
                },
                AudioMicUser {
                    pid: 2002,
                    app: Some("OBS".to_owned()),
                },
                AudioMicUser {
                    pid: 3003,
                    app: Some("QuickTime Player".to_owned()),
                },
            ],
            ..AudioSnapshot::default()
        })),
    );
    let _ = harness.check_bar_and_panel_visuals(INDICATORS_ID, None, &bar_opts)?;

    // All three active simultaneously (Focus + 3 mic users + Stay Awake)
    let _ = harness.click(BAR_TARGET, "Power".to_owned())?;
    let _ = harness.click(POWER_PANEL_TARGET, "Display".to_owned())?;
    let now = harness.now();
    harness
        .driver_mut()
        .flush_plugin_events(now, WallTime::EPOCH);
    let _ = harness.check_bar_and_panel_visuals(INDICATORS_ID, None, &bar_opts)?;

    // Stay awake only (clear focus & mic)
    push(
        &mut harness,
        focus_tc,
        TopicPayload::Focus(Arc::new(FocusSnapshot {
            available: true,
            active: false,
            mode: None,
            name: None,
        })),
    );
    push(
        &mut harness,
        audio_tc,
        TopicPayload::Audio(Arc::new(AudioSnapshot::default())),
    );
    let _ = harness.check_bar_and_panel_visuals(INDICATORS_ID, None, &bar_opts)?;
    Ok(())
}

impl IndicatorsApp {
    fn open() -> Result<Self, Failure> {
        if !MATRIX_CHECKED.load(Ordering::Relaxed) {
            check_visual_matrix()?;
            MATRIX_CHECKED.store(true, Ordering::Relaxed);
        }
        let fake = Arc::new(FakePlatform::new());
        let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
        let harness = PluginHarness::boot(
            "indicators",
            &shell_config_json(true, true),
            platform,
            4444,
            |_| Ok(()),
        )?;
        Ok(Self {
            harness,
            fake,
            enabled: true,
            power_enabled: true,
            power_panel_open: false,
            awake: AwakeMode::Off,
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

    fn awake_active(&self) -> bool {
        self.awake != AwakeMode::Off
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
        let awake_active = self.awake_active();
        let expect_pill = self.enabled && (focus_active || mic_active || awake_active);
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
        let expected_icons =
            usize::from(focus_active) + usize::from(mic_active) + usize::from(awake_active);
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
            IndicatorsAction::SelectAwake { mode } => {
                if self.power_enabled && !self.power_panel_open {
                    let _ = self.harness.click(BAR_TARGET, "Power".to_owned())?;
                    self.power_panel_open = true;
                }
                let _ = self
                    .harness
                    .click(POWER_PANEL_TARGET, awake_label(mode).to_owned())?;
                if self.power_enabled {
                    let now = self.harness.now();
                    self.harness
                        .driver_mut()
                        .flush_plugin_events(now, WallTime::EPOCH);
                    self.awake = mode;
                }
                if self.fake.stay_awake_mode() != self.awake {
                    return Err(Failure::mismatch(
                        "stay-awake-mode",
                        format!("{:?}", self.awake),
                        format!("{:?}", self.fake.stay_awake_mode()),
                    ));
                }
                self.assert_bar_matches()?;
                Ok(json!({ "awake": self.awake }))
            }
            IndicatorsAction::Enabled { enabled } => {
                self.enabled = enabled;
                self.harness
                    .reload_config(&shell_config_json(enabled, self.power_enabled))?;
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
            IndicatorsAction::PowerEnabled { enabled } => {
                self.power_enabled = enabled;
                if !enabled {
                    self.power_panel_open = false;
                    self.awake = AwakeMode::Off;
                }
                self.harness
                    .reload_config(&shell_config_json(self.enabled, enabled))?;
                let now = self.harness.now();
                self.harness
                    .driver_mut()
                    .flush_plugin_events(now, WallTime::EPOCH);
                if self.fake.stay_awake_mode() != self.awake {
                    return Err(Failure::mismatch(
                        "stay-awake-on-power-toggle",
                        format!("{:?}", self.awake),
                        format!("{:?}", self.fake.stay_awake_mode()),
                    ));
                }
                self.assert_bar_matches()?;
                Ok(json!({ "powerEnabled": enabled }))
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
            "powerEnabled": app.power_enabled,
            "focusActive": app.focus_active(),
            "micActive": app.mic_active(),
            "awake": app.awake,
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
                "gary.indicators menu bar plugin: synchronous Focus, Audio, and Stay Awake Power topic updates, visibility gating, icon count, enable/disable"
                    .to_owned(),
            ),
            max_steps: Some(16),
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
                }],
            })
            .weight(3),
            Choice::exact(IndicatorsAction::Mic {
                users: vec![
                    AudioMicUser {
                        pid: 1001,
                        app: Some("Zoom".to_owned()),
                    },
                    AudioMicUser {
                        pid: 2002,
                        app: Some("OBS".to_owned()),
                    },
                ],
            }),
            Choice::exact(IndicatorsAction::Mic {
                users: vec![
                    AudioMicUser {
                        pid: 1001,
                        app: Some("Zoom".to_owned()),
                    },
                    AudioMicUser {
                        pid: 2002,
                        app: Some("OBS".to_owned()),
                    },
                    AudioMicUser {
                        pid: 3003,
                        app: Some("QuickTime Player".to_owned()),
                    },
                ],
            }),
            Choice::exact(IndicatorsAction::Mic { users: Vec::new() }).weight(2),
            Choice::exact(IndicatorsAction::SelectAwake {
                mode: AwakeMode::Off,
            })
            .weight(2),
            Choice::exact(IndicatorsAction::SelectAwake {
                mode: AwakeMode::System,
            })
            .weight(3),
            Choice::exact(IndicatorsAction::SelectAwake {
                mode: AwakeMode::Display,
            })
            .weight(3),
            Choice::exact(IndicatorsAction::Enabled { enabled: false }),
            Choice::exact(IndicatorsAction::Enabled { enabled: true }),
            Choice::exact(IndicatorsAction::PowerEnabled { enabled: false }),
            Choice::exact(IndicatorsAction::PowerEnabled { enabled: true }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: IndicatorsAction) -> Result<(), Failure> {
        w.send("indicators", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<IndicatorsApp>("indicators");
        app.harness
            .check_plugin_invariants(INDICATORS_ID, app.enabled)?;
        app.harness
            .check_plugin_invariants(POWER_ID, app.power_enabled)?;
        app.fake
            .check_invariants()
            .map_err(|v| Failure::assert("fake-invariants", v.to_string()))
    }
}
