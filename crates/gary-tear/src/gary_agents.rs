//! Synchronous zero-wait Tear model for the built-in `gary.agents` plugin.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gary_core::Event;
use gary_protocol::Request;
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    AgentProblem, AgentProblemKind, AgentProviderId, AgentProviderSnapshot, AgentWindow,
    AgentsSnapshot, CapabilityName, ClockSnapshot, Platform, SurfaceAddress, Topic,
    TopicCapability, TopicPayload, WallTime,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::plugin_harness::PluginHarness;
use crate::ui_check::{PANEL_SHADOW_PAD, VisualOpts};

const AGENTS_ID: &str = "gary.agents";
const BAR_TARGET: &str = "builtin.bar";
const PANEL_TARGET: &str = "gary.agents:main";
const NOW_UNIX: i64 = 1_797_959_000;

static MATRIX_CHECKED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentsMode {
    AllPopulated,
    Problems,
    NoneEnabled,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum AgentsAction {
    PublishAgents { mode: AgentsMode },
    ClickBar,
    ClickChoose,
    ClickRefresh,
    EscapePanel,
    SetEnabled { enabled: bool },
}

fn shell_config_json(enabled: bool) -> String {
    if enabled {
        format!(r#"{{ "enabled": ["{AGENTS_ID}"], "bar": {{ "right": ["{AGENTS_ID}"] }} }}"#)
    } else {
        r#"{ "enabled": [] }"#.to_owned()
    }
}

fn sample_snapshot(mode: AgentsMode) -> AgentsSnapshot {
    match mode {
        AgentsMode::AllPopulated => AgentsSnapshot {
            checked_at_unix: NOW_UNIX,
            providers: vec![
                AgentProviderSnapshot {
                    id: AgentProviderId::Antigravity,
                    enabled: true,
                    plan: None,
                    windows: vec![
                        AgentWindow {
                            label: "Session".to_owned(),
                            used_percent: 16.0,
                            resets_at_unix: Some(NOW_UNIX + 3 * 3_600 + 4 * 60),
                            period_secs: Some(5 * 3_600),
                        },
                        AgentWindow {
                            label: "Weekly".to_owned(),
                            used_percent: 50.0,
                            resets_at_unix: Some(NOW_UNIX + 2 * 86_400 + 22 * 3_600),
                            period_secs: Some(7 * 86_400),
                        },
                    ],
                    fetched_at_unix: Some(NOW_UNIX),
                    problem: None,
                },
                AgentProviderSnapshot {
                    id: AgentProviderId::Codex,
                    enabled: true,
                    plan: Some("Free".to_owned()),
                    windows: vec![AgentWindow {
                        label: "Monthly".to_owned(),
                        used_percent: 94.0,
                        resets_at_unix: Some(NOW_UNIX + 19 * 86_400),
                        period_secs: Some(30 * 86_400),
                    }],
                    fetched_at_unix: Some(NOW_UNIX),
                    problem: None,
                },
                AgentProviderSnapshot {
                    id: AgentProviderId::Grok,
                    enabled: true,
                    plan: None,
                    windows: vec![AgentWindow {
                        label: "Monthly".to_owned(),
                        used_percent: 42.0,
                        resets_at_unix: Some(NOW_UNIX + 9 * 86_400),
                        period_secs: Some(30 * 86_400),
                    }],
                    fetched_at_unix: Some(NOW_UNIX),
                    problem: None,
                },
                AgentProviderSnapshot {
                    id: AgentProviderId::OpenCodeGo,
                    enabled: true,
                    plan: None,
                    windows: vec![AgentWindow {
                        label: "Weekly".to_owned(),
                        used_percent: 25.0,
                        resets_at_unix: Some(NOW_UNIX + 4 * 86_400),
                        period_secs: Some(7 * 86_400),
                    }],
                    fetched_at_unix: Some(NOW_UNIX),
                    problem: None,
                },
            ],
        },
        AgentsMode::Problems => AgentsSnapshot {
            checked_at_unix: NOW_UNIX,
            providers: vec![
                AgentProviderSnapshot {
                    id: AgentProviderId::Antigravity,
                    enabled: true,
                    plan: None,
                    windows: Vec::new(),
                    fetched_at_unix: None,
                    problem: Some(AgentProblem {
                        kind: AgentProblemKind::SignedOut,
                        message: "Run `agy login`".to_owned(),
                        retry_at_unix: None,
                    }),
                },
                AgentProviderSnapshot {
                    id: AgentProviderId::Codex,
                    enabled: true,
                    plan: None,
                    windows: Vec::new(),
                    fetched_at_unix: None,
                    problem: Some(AgentProblem {
                        kind: AgentProblemKind::RateLimited,
                        message: "Rate limited, retrying soon".to_owned(),
                        retry_at_unix: Some(NOW_UNIX + 300),
                    }),
                },
                AgentProviderSnapshot {
                    id: AgentProviderId::Grok,
                    enabled: true,
                    plan: None,
                    windows: Vec::new(),
                    fetched_at_unix: None,
                    problem: Some(AgentProblem {
                        kind: AgentProblemKind::Unavailable,
                        message: "Request failed".to_owned(),
                        retry_at_unix: None,
                    }),
                },
                AgentProviderSnapshot {
                    id: AgentProviderId::OpenCodeGo,
                    enabled: false,
                    plan: None,
                    windows: Vec::new(),
                    fetched_at_unix: None,
                    problem: None,
                },
            ],
        },
        AgentsMode::NoneEnabled => AgentsSnapshot {
            checked_at_unix: NOW_UNIX,
            providers: AgentProviderId::ALL
                .into_iter()
                .map(|id| AgentProviderSnapshot {
                    id,
                    enabled: false,
                    plan: None,
                    windows: Vec::new(),
                    fetched_at_unix: None,
                    problem: None,
                })
                .collect(),
        },
    }
}

pub struct AgentsApp {
    harness: PluginHarness,
    enabled: bool,
    panel_open: bool,
    choosing: bool,
}

impl AgentsApp {
    fn open() -> Result<Self, Failure> {
        let fake = Arc::new(FakePlatform::new());
        let platform: Arc<dyn Platform> = fake;
        let harness =
            PluginHarness::boot("agents", &shell_config_json(true), platform, 4545, |_| {
                Ok(())
            })?;
        let mut app = Self {
            harness,
            enabled: true,
            panel_open: false,
            choosing: false,
        };
        if !MATRIX_CHECKED.load(Ordering::Relaxed) {
            app.check_visual_matrix()?;
            MATRIX_CHECKED.store(true, Ordering::Relaxed);
        }
        Ok(app)
    }

    fn publish_clock(&mut self) -> Result<(), Failure> {
        let tc = TopicCapability::try_new(CapabilityName::Clock)
            .ok_or_else(|| Failure::assert("clock-cap", "clock has no topic"))?;
        let formatted: Arc<str> = Arc::from("18:10");
        self.harness.now_ms += 10;
        let now = self.harness.now();
        self.harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::Clock(ClockSnapshot {
                    unix: NOW_UNIX,
                    hour: 18,
                    minute: 10,
                    second: 0,
                    utc_offset_secs: 0,
                    text: Arc::clone(&formatted),
                    formatted,
                }),
            },
        );
        self.harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
        Ok(())
    }

    fn publish_agents(&mut self, mode: AgentsMode) -> Result<(), Failure> {
        let tc = TopicCapability::try_new(CapabilityName::Agents)
            .ok_or_else(|| Failure::assert("agents-cap", "agents has no topic"))?;
        self.harness.now_ms += 10;
        let now = self.harness.now();
        self.harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::Agents(Arc::new(sample_snapshot(mode))),
            },
        );
        self.harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
        Ok(())
    }

    fn check_visual_matrix(&mut self) -> Result<(), Failure> {
        let opts = VisualOpts::panel(PANEL_SHADOW_PAD);
        self.publish_clock()?;
        for mode in [
            AgentsMode::AllPopulated,
            AgentsMode::Problems,
            AgentsMode::NoneEnabled,
        ] {
            self.publish_agents(mode)?;
            let _ = self
                .harness
                .check_bar_and_panel_visuals(AGENTS_ID, Some("main"), &opts)?;
            // Bar must never render text labels even when a provider is at 94%.
            let bar_els = self.harness.bar_elements()?;
            for e in &bar_els {
                if let Some(txt) = e.get("text").and_then(Value::as_str)
                    && !txt.trim().is_empty()
                {
                    return Err(Failure::assert(
                        "agents-bar-icon-only",
                        format!("unexpected bar text {txt:?} in {mode:?}"),
                    ));
                }
            }
        }
        // Check Choose view layout as well.
        self.publish_agents(AgentsMode::AllPopulated)?;
        let _ = self.harness.click(BAR_TARGET, "Agents".to_owned())?;
        let _ = self
            .harness
            .click(PANEL_TARGET, "Choose agents".to_owned())?;
        let _ = self
            .harness
            .check_bar_and_panel_visuals(AGENTS_ID, Some("main"), &opts)?;
        let _ = self.harness.click(BAR_TARGET, "Agents".to_owned())?;
        Ok(())
    }

    fn apply(&mut self, action: AgentsAction) -> Result<Value, Failure> {
        match action {
            AgentsAction::PublishAgents { mode } => {
                self.publish_agents(mode)?;
                Ok(json!({ "published": true }))
            }
            AgentsAction::ClickBar => {
                let res = self.harness.click(BAR_TARGET, "Agents".to_owned())?;
                if self.enabled {
                    self.panel_open = !self.panel_open;
                    if !self.panel_open {
                        self.choosing = false;
                    }
                }
                Ok(res)
            }
            AgentsAction::ClickChoose => {
                let res = self
                    .harness
                    .click(PANEL_TARGET, "Choose agents".to_owned())?;
                if self.enabled && self.panel_open {
                    self.choosing = !self.choosing;
                }
                Ok(res)
            }
            AgentsAction::ClickRefresh => self.harness.click(PANEL_TARGET, "Refresh".to_owned()),
            AgentsAction::EscapePanel => {
                let target = SurfaceAddress::parse(PANEL_TARGET)
                    .map_err(|e| Failure::assert("addr", e.to_string()))?;
                let res = self.harness.ipc(Request::Key {
                    target,
                    key: "Escape".to_owned(),
                })?;
                if self.enabled && self.panel_open {
                    let now = self.harness.now();
                    self.harness
                        .driver_mut()
                        .flush_plugin_events(now, WallTime::EPOCH);
                    self.panel_open = false;
                    self.choosing = false;
                }
                Ok(res)
            }
            AgentsAction::SetEnabled { enabled } => {
                self.enabled = enabled;
                if !enabled {
                    self.panel_open = false;
                    self.choosing = false;
                }
                self.harness.reload_config(&shell_config_json(enabled))?;
                let now = self.harness.now();
                self.harness
                    .driver_mut()
                    .flush_plugin_events(now, WallTime::EPOCH);
                Ok(json!({ "enabled": enabled }))
            }
        }
    }
}

struct AgentsHost;

impl Host for AgentsHost {
    type App = AgentsApp;
    type Action = AgentsAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<AgentsApp, Failure> {
        AgentsApp::open()
    }

    fn act(
        &self,
        app: &mut AgentsApp,
        action: AgentsAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &AgentsApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "enabled": app.enabled,
            "panelOpen": app.panel_open,
            "choosing": app.choosing,
        }))
    }
}

pub struct GaryAgentsTest;

impl Test for GaryAgentsTest {
    type State = ();
    type Action = AgentsAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-agents".to_owned(),
            description: Some(
                "gary.agents monochrome icon-only menu bar item and quota panel: all 4 providers, pace ticks, problem states, Choose view, Refresh, Escape reset"
                    .to_owned(),
            ),
            max_steps: Some(14),
            bug: None,
            services: None,
            hosts: vec!["agents".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("agents", AgentsHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<AgentsAction>> {
        vec![
            Choice::exact(AgentsAction::PublishAgents {
                mode: AgentsMode::AllPopulated,
            })
            .weight(3),
            Choice::exact(AgentsAction::PublishAgents {
                mode: AgentsMode::Problems,
            })
            .weight(2),
            Choice::exact(AgentsAction::PublishAgents {
                mode: AgentsMode::NoneEnabled,
            }),
            Choice::exact(AgentsAction::ClickBar).weight(3),
            Choice::exact(AgentsAction::ClickChoose).weight(2),
            Choice::exact(AgentsAction::ClickRefresh),
            Choice::exact(AgentsAction::EscapePanel),
            Choice::exact(AgentsAction::SetEnabled { enabled: false }),
            Choice::exact(AgentsAction::SetEnabled { enabled: true }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: AgentsAction) -> Result<(), Failure> {
        w.send("agents", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<AgentsApp>("agents");
        app.harness.check_plugin_invariants(AGENTS_ID, app.enabled)
    }
}
