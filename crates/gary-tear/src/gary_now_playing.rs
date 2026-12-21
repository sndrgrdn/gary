//! Synchronous zero-wait Tear model for the built-in `gary.now-playing` plugin.

use std::sync::Arc;

use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{MediaCommand, NowPlayingSnapshot, Platform, WallTime};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::plugin_harness::PluginHarness;

const NP_ID: &str = "gary.now-playing";
const BAR_TARGET: &str = "builtin.bar";
const PANEL_TARGET: &str = "gary.now-playing:panel";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum NowPlayingAction {
    SetTrack {
        title: String,
        artist: Option<String>,
        album: Option<String>,
        is_playing: bool,
        duration: Option<f64>,
        elapsed: Option<f64>,
    },
    ClearTrack,
    ClickBar,
    ClickPanelControl {
        label: String,
    },
    SetEnabled {
        enabled: bool,
    },
}

fn shell_config_json(enabled: bool) -> String {
    if enabled {
        format!(r#"{{ "enabled": ["{NP_ID}"], "bar": {{ "centerBegin": ["{NP_ID}"] }} }}"#)
    } else {
        r#"{ "enabled": [] }"#.to_owned()
    }
}

pub struct NowPlayingApp {
    harness: PluginHarness,
    fake: Arc<FakePlatform>,
    enabled: bool,
    panel_open: bool,
    track: Option<NowPlayingSnapshot>,
}

impl NowPlayingApp {
    fn open() -> Result<Self, Failure> {
        let fake = Arc::new(FakePlatform::new());
        let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
        let harness =
            PluginHarness::boot("np", &shell_config_json(true), platform, 4343, |_| Ok(()))?;
        Ok(Self {
            harness,
            fake,
            enabled: true,
            panel_open: false,
            track: None,
        })
    }

    fn active_title(&self) -> Option<&str> {
        self.track
            .as_ref()
            .and_then(|s| s.title.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    fn bar_label(&self) -> Option<String> {
        let title = self.active_title()?;
        let artist = self
            .track
            .as_ref()
            .and_then(|s| s.artist.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        Some(match artist {
            Some(a) => format!("{a} · {title}"),
            None => title.to_owned(),
        })
    }

    fn tick(&mut self) {
        self.harness.now_ms += 200;
        let now = self.harness.now();
        let _ignored = self.harness.driver_mut().tick_feeds(now, WallTime::EPOCH);
        self.harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
    }

    fn assert_bar_matches(&mut self) -> Result<(), Failure> {
        let elements = self.harness.bar_elements()?;
        let has_pill = elements
            .iter()
            .any(|el| el.get("label").and_then(Value::as_str) == Some("Now Playing"));
        let expect_pill = self.enabled && self.active_title().is_some();
        if has_pill != expect_pill {
            return Err(Failure::mismatch("bar-pill", expect_pill, has_pill));
        }
        if let Some(expected_label) = expect_pill.then(|| self.bar_label()).flatten() {
            let has_label = elements
                .iter()
                .any(|el| el.get("text").and_then(Value::as_str) == Some(expected_label.as_str()));
            if !has_label {
                return Err(Failure::assert(
                    "missing-bar-title",
                    format!("expected bar text {expected_label:?}"),
                ));
            }
        }
        Ok(())
    }

    fn assert_panel_matches(&mut self) -> Result<(), Failure> {
        if !self.enabled || !self.panel_open {
            return Ok(());
        }
        let elements = self.harness.surface_elements(PANEL_TARGET)?;
        match self.active_title() {
            Some(title) => {
                let has_title = elements
                    .iter()
                    .any(|el| el.get("text").and_then(Value::as_str) == Some(title));
                if !has_title {
                    return Err(Failure::assert(
                        "missing-panel-title",
                        format!("expected panel title {title:?}"),
                    ));
                }
                let toggle = if self.track.as_ref().is_some_and(|t| t.is_playing) {
                    "Pause"
                } else {
                    "Play"
                };
                let has_toggle = elements
                    .iter()
                    .any(|el| el.get("label").and_then(Value::as_str) == Some(toggle));
                if !has_toggle {
                    return Err(Failure::assert(
                        "missing-panel-toggle",
                        format!("expected panel button {toggle:?}"),
                    ));
                }
            }
            None => {
                let has_empty = elements
                    .iter()
                    .any(|el| el.get("text").and_then(Value::as_str) == Some("Nothing playing"));
                if !has_empty {
                    return Err(Failure::assert(
                        "missing-empty-state",
                        "expected 'Nothing playing' in panel",
                    ));
                }
            }
        }
        Ok(())
    }

    fn apply(&mut self, action: NowPlayingAction) -> Result<Value, Failure> {
        match action {
            NowPlayingAction::SetTrack {
                title,
                artist,
                album,
                is_playing,
                duration,
                elapsed,
            } => {
                let snap = NowPlayingSnapshot {
                    title: Some(title),
                    artist,
                    album,
                    is_playing,
                    duration,
                    elapsed,
                    artwork: None,
                };
                self.fake.set_now_playing(snap.clone());
                self.track = Some(snap);
                self.tick();
                self.assert_bar_matches()?;
                self.assert_panel_matches()?;
                Ok(json!({ "playing": is_playing }))
            }
            NowPlayingAction::ClearTrack => {
                self.fake.set_now_playing(NowPlayingSnapshot::default());
                self.track = None;
                self.tick();
                self.assert_bar_matches()?;
                self.assert_panel_matches()?;
                Ok(json!({ "cleared": true }))
            }
            NowPlayingAction::ClickBar => {
                let res = self.harness.click(BAR_TARGET, "Now Playing".to_owned())?;
                if self.enabled && self.active_title().is_some() {
                    self.panel_open = !self.panel_open;
                    self.assert_panel_matches()?;
                }
                Ok(res)
            }
            NowPlayingAction::ClickPanelControl { label } => {
                let _ignored = self.fake.take_mutations();
                let res = self.harness.click(PANEL_TARGET, label.clone())?;
                let expected = if self.enabled && self.active_title().is_some() {
                    let playing = self.track.as_ref().is_some_and(|t| t.is_playing);
                    match label.as_str() {
                        "Previous" => Some(MediaCommand::Previous),
                        "Next" => Some(MediaCommand::Next),
                        "Pause" if playing => Some(MediaCommand::Toggle),
                        "Play" if !playing => Some(MediaCommand::Toggle),
                        _ => None,
                    }
                } else {
                    None
                };
                let mutations = self.fake.take_mutations();
                if let Some(cmd) = expected {
                    let saw = mutations
                        .iter()
                        .any(|m| matches!(m, FakeMutation::MediaCommand(got) if *got == cmd));
                    if !saw {
                        return Err(Failure::assert(
                            "missing-media-command",
                            format!("expected {cmd:?} for click {label:?}, got {mutations:?}"),
                        ));
                    }
                } else if mutations
                    .iter()
                    .any(|m| matches!(m, FakeMutation::MediaCommand(_)))
                {
                    return Err(Failure::assert(
                        "unexpected-media-command",
                        format!("did not expect command for {label:?}, got {mutations:?}"),
                    ));
                }
                Ok(res)
            }
            NowPlayingAction::SetEnabled { enabled } => {
                self.enabled = enabled;
                if !enabled {
                    self.panel_open = false;
                }
                self.harness.reload_config(&shell_config_json(enabled))?;
                self.tick();
                self.assert_bar_matches()?;
                Ok(json!({ "enabled": enabled }))
            }
        }
    }
}

struct NowPlayingHost;

impl Host for NowPlayingHost {
    type App = NowPlayingApp;
    type Action = NowPlayingAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<NowPlayingApp, Failure> {
        NowPlayingApp::open()
    }

    fn act(
        &self,
        app: &mut NowPlayingApp,
        action: NowPlayingAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &NowPlayingApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "enabled": app.enabled,
            "panelOpen": app.panel_open,
            "hasTrack": app.active_title().is_some(),
        }))
    }
}

pub struct GaryNowPlayingTest;

impl Test for GaryNowPlayingTest {
    type State = ();
    type Action = NowPlayingAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-now-playing".to_owned(),
            description: Some(
                "gary.now-playing menu bar item and panel: live feed updates, toggle panel, transport commands, enable/disable"
                    .to_owned(),
            ),
            max_steps: Some(15),
            bug: None,
            services: None,
            hosts: vec!["np".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("np", NowPlayingHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<NowPlayingAction>> {
        vec![
            Choice::exact(NowPlayingAction::SetTrack {
                title: "Duality".to_owned(),
                artist: Some("Waywell".to_owned()),
                album: Some("Single".to_owned()),
                is_playing: true,
                duration: Some(187.0),
                elapsed: Some(135.0),
            })
            .weight(3),
            Choice::exact(NowPlayingAction::SetTrack {
                title: "Paused Song".to_owned(),
                artist: Some("Artist".to_owned()),
                album: None,
                is_playing: false,
                duration: Some(240.0),
                elapsed: Some(30.0),
            })
            .weight(2),
            Choice::exact(NowPlayingAction::SetTrack {
                title: "Live Stream".to_owned(),
                artist: None,
                album: None,
                is_playing: true,
                duration: None,
                elapsed: None,
            }),
            Choice::exact(NowPlayingAction::ClearTrack).weight(2),
            Choice::exact(NowPlayingAction::ClickBar).weight(3),
            Choice::exact(NowPlayingAction::ClickPanelControl {
                label: "Previous".to_owned(),
            }),
            Choice::exact(NowPlayingAction::ClickPanelControl {
                label: "Pause".to_owned(),
            }),
            Choice::exact(NowPlayingAction::ClickPanelControl {
                label: "Play".to_owned(),
            }),
            Choice::exact(NowPlayingAction::ClickPanelControl {
                label: "Next".to_owned(),
            }),
            Choice::exact(NowPlayingAction::SetEnabled { enabled: false }),
            Choice::exact(NowPlayingAction::SetEnabled { enabled: true }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: NowPlayingAction) -> Result<(), Failure> {
        w.send("np", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<NowPlayingApp>("np");
        app.harness.check_plugin_invariants(NP_ID, app.enabled)
    }
}
