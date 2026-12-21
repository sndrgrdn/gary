//! Synchronous zero-wait Tear model for the built-in `gary.now-playing` plugin.

mod geometry;

use std::sync::Arc;

use gary_core::MountState;
use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{DisplayId, MediaCommand, NowPlayingSnapshot, Platform, PluginId, Rect, WallTime};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use self::geometry::{GeometrySnapshot, assert_geometry_unchanged, core_rect_to_arr, parse_rect};
use crate::plugin_harness::PluginHarness;

const NP_ID: &str = "gary.now-playing";
const PANEL_SURFACE: &str = "panel";
const DISPLAY_ID: &str = "cg-1";
const BAR_TARGET: &str = "builtin.bar";
const PANEL_TARGET: &str = "gary.now-playing:panel";
const MARQUEE_MAX_W: f32 = 200.0;
const BAR_FONT_PX: f32 = 12.5;
const TITLE_FONT_PX: f32 = 14.0;
const SUBTITLE_FONT_PX: f32 = 12.5;

fn marquee_overflows(text: &str, size_px: f32) -> bool {
    !text.is_empty() && (text.chars().count() as f32) * size_px * 0.54 > MARQUEE_MAX_W
}

fn assert_marquee_tracks(
    tag: &'static str,
    elements: &[Value],
    expected_key: Option<&str>,
) -> Result<(), Failure> {
    let actual_tracks: Vec<&str> = elements
        .iter()
        .filter_map(|el| el.get("key").and_then(Value::as_str))
        .filter(|k| k.starts_with("marquee:") && k.ends_with(":track"))
        .collect();
    let expected_track = expected_key.map(|k| format!("{k}:track"));
    let expected_slice: Vec<&str> = expected_track.as_deref().into_iter().collect();
    if actual_tracks != expected_slice {
        return Err(Failure::mismatch(
            tag,
            format!("{expected_slice:?}"),
            format!("{actual_tracks:?}"),
        ));
    }
    Ok(())
}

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
    HoverBar,
    UnhoverBar,
    HoverPanelTitle,
    HoverPanelSubtitle,
    UnhoverPanel,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PanelPointer {
    Elsewhere,
    Title,
    Subtitle,
}

pub struct NowPlayingApp {
    harness: PluginHarness,
    fake: Arc<FakePlatform>,
    enabled: bool,
    panel_open: bool,
    track: Option<NowPlayingSnapshot>,
    hovered_bar: Option<String>,
    hovered_panel: Option<String>,
    pointer_on_bar: bool,
    panel_pointer: PanelPointer,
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
            hovered_bar: None,
            hovered_panel: None,
            pointer_on_bar: false,
            panel_pointer: PanelPointer::Elsewhere,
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

    fn subtitle(&self) -> Option<String> {
        let track = self.track.as_ref()?;
        let artist = track
            .artist
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let album = track
            .album
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match (artist, album) {
            (Some(a), Some(b)) => Some(format!("{a} · {b}")),
            (Some(a), None) => Some(a.to_owned()),
            (None, Some(b)) => Some(b.to_owned()),
            (None, None) => None,
        }
    }

    fn bar_marquee_key(&self) -> Option<String> {
        let label = self.bar_label()?;
        marquee_overflows(&label, BAR_FONT_PX).then(|| format!("marquee:{label}:0"))
    }

    fn panel_title_marquee_key(&self) -> Option<String> {
        let title = self.active_title()?;
        marquee_overflows(title, TITLE_FONT_PX).then(|| format!("marquee:{title}:0"))
    }

    fn panel_subtitle_marquee_key(&self) -> Option<String> {
        let sub = self.subtitle()?;
        marquee_overflows(&sub, SUBTITLE_FONT_PX).then(|| format!("marquee:{sub}:0"))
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
        let expected_key = expect_pill
            .then(|| self.bar_marquee_key())
            .flatten()
            .filter(|k| self.hovered_bar.as_deref() == Some(k.as_str()));
        assert_marquee_tracks("bar-marquee-tracks", &elements, expected_key.as_deref())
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
                let title_key = self.panel_title_marquee_key();
                let sub_key = self.panel_subtitle_marquee_key();
                let expected_key = self
                    .hovered_panel
                    .as_deref()
                    .filter(|h| title_key.as_deref() == Some(*h) || sub_key.as_deref() == Some(*h));
                assert_marquee_tracks("panel-marquee-tracks", &elements, expected_key)?;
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

    fn hover_marquee(
        &mut self,
        target: &str,
        key: &str,
        err_tag: &'static str,
    ) -> Result<Value, Failure> {
        let res = self.harness.hover(target, key.to_owned())?;
        if res.get("handled").and_then(Value::as_bool) != Some(true) {
            return Err(Failure::assert(
                err_tag,
                format!("expected hover on {key:?} to match"),
            ));
        }
        Ok(res)
    }

    fn mounted_panel_rect(&self) -> Option<[f32; 4]> {
        self.harness
            .driver()
            .shell()
            .surfaces()
            .mounts()
            .iter()
            .find_map(|(key, state)| {
                if key.plugin.as_str() == NP_ID
                    && key.surface.as_str() == PANEL_SURFACE
                    && let MountState::Mounted { rect, .. } = state
                {
                    Some(core_rect_to_arr(*rect))
                } else {
                    None
                }
            })
    }

    fn measured_panel_rect(&mut self) -> Result<Option<[f32; 4]>, Failure> {
        if !self.enabled || !self.panel_open {
            return Ok(None);
        }
        let plugin =
            PluginId::parse(NP_ID).map_err(|e| Failure::assert("plugin-id", e.to_string()))?;
        let display = DisplayId::parse(DISPLAY_ID)
            .map_err(|e| Failure::assert("display-id", e.to_string()))?;
        let fallback = Rect::new(0.0, 0.0, 320.0, 200.0);
        Ok(Some(core_rect_to_arr(
            self.harness
                .driver_mut()
                .fit_surface_rect(&plugin, PANEL_SURFACE, &display, fallback),
        )))
    }

    fn snapshot_geometry(&mut self) -> Result<GeometrySnapshot, Failure> {
        let mounted_panel = self.mounted_panel_rect();
        let measured_panel = self.measured_panel_rect()?;
        let panel_elements = if self.enabled && self.panel_open {
            self.harness.surface_elements(PANEL_TARGET)?
        } else {
            Vec::new()
        };
        let bar_elements = self.harness.bar_elements()?;
        let bar_pill = bar_elements
            .iter()
            .find(|el| el.get("label").and_then(Value::as_str) == Some("Now Playing"))
            .map(parse_rect)
            .transpose()?;
        Ok(GeometrySnapshot {
            mounted_panel,
            measured_panel,
            panel_elements,
            bar_elements,
            bar_pill,
        })
    }

    fn bump_elapsed_for_live_tick(&mut self) -> bool {
        if let Some(track) = self.track.as_mut()
            && let Some(duration) = track.duration
            && duration > 1.0
        {
            let cur = track.elapsed.unwrap_or(0.0);
            let next = if cur + 1.0 <= duration {
                cur + 1.0
            } else {
                cur - 1.0
            };
            track.elapsed = Some(next.max(0.0));
            self.fake.set_now_playing(track.clone());
            return true;
        }
        false
    }

    fn assert_hover_cycle_invariance(
        &mut self,
        phase: &str,
        before: &GeometrySnapshot,
    ) -> Result<(), Failure> {
        let after_hover = self.snapshot_geometry()?;
        assert_geometry_unchanged(&format!("{phase}:hover"), before, &after_hover, false)?;
        let elapsed_changed = self.bump_elapsed_for_live_tick();
        self.tick();
        self.assert_bar_matches()?;
        self.assert_panel_matches()?;
        let after_tick = self.snapshot_geometry()?;
        assert_geometry_unchanged(
            &format!("{phase}:tick-while-hovered"),
            before,
            &after_tick,
            elapsed_changed,
        )
    }

    fn clear_hover(&mut self) {
        self.hovered_bar = None;
        self.hovered_panel = None;
        self.pointer_on_bar = false;
        self.panel_pointer = PanelPointer::Elsewhere;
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
                let next_bar = self.bar_marquee_key();
                self.hovered_bar = if self.pointer_on_bar {
                    next_bar
                } else {
                    self.hovered_bar
                        .take()
                        .filter(|h| next_bar.as_ref() == Some(h))
                };
                self.hovered_panel = match self.panel_pointer {
                    PanelPointer::Elsewhere => None,
                    PanelPointer::Title => self.panel_title_marquee_key(),
                    PanelPointer::Subtitle => self.panel_subtitle_marquee_key(),
                };
                self.tick();
                self.assert_bar_matches()?;
                self.assert_panel_matches()?;
                Ok(json!({ "playing": is_playing }))
            }
            NowPlayingAction::ClearTrack => {
                self.fake.set_now_playing(NowPlayingSnapshot::default());
                self.track = None;
                self.hovered_bar = None;
                self.hovered_panel = None;
                self.tick();
                self.assert_bar_matches()?;
                self.assert_panel_matches()?;
                Ok(json!({ "cleared": true }))
            }
            NowPlayingAction::ClickBar => {
                let res = self.harness.click(BAR_TARGET, "Now Playing".to_owned())?;
                if self.enabled && self.active_title().is_some() {
                    let was_open = self.panel_open;
                    self.panel_open = !self.panel_open;
                    if was_open {
                        self.clear_hover();
                    } else {
                        self.pointer_on_bar = true;
                        self.hovered_bar = self.bar_marquee_key();
                    }
                    self.assert_bar_matches()?;
                    self.assert_panel_matches()?;
                }
                Ok(res)
            }
            NowPlayingAction::HoverBar => {
                if self.enabled
                    && let Some(key) = self.bar_marquee_key()
                {
                    let before = self.snapshot_geometry()?;
                    let res = self.hover_marquee(BAR_TARGET, &key, "hover-bar-unhandled")?;
                    self.pointer_on_bar = true;
                    self.hovered_bar = Some(key);
                    self.assert_bar_matches()?;
                    self.assert_hover_cycle_invariance("hover-bar", &before)?;
                    return Ok(res);
                }
                Ok(json!({ "skipped": true }))
            }
            NowPlayingAction::UnhoverBar => {
                if self.enabled && self.active_title().is_some() {
                    let before = self.snapshot_geometry()?;
                    let res = self.harness.hover(BAR_TARGET, "bar.root".to_owned())?;
                    self.pointer_on_bar = false;
                    self.hovered_bar = None;
                    self.assert_bar_matches()?;
                    let after = self.snapshot_geometry()?;
                    assert_geometry_unchanged("unhover-bar", &before, &after, false)?;
                    return Ok(res);
                }
                Ok(json!({ "skipped": true }))
            }
            NowPlayingAction::HoverPanelTitle => {
                if self.enabled
                    && self.panel_open
                    && let Some(key) = self.panel_title_marquee_key()
                {
                    let before = self.snapshot_geometry()?;
                    let res =
                        self.hover_marquee(PANEL_TARGET, &key, "hover-panel-title-unhandled")?;
                    self.panel_pointer = PanelPointer::Title;
                    self.hovered_panel = Some(key);
                    self.assert_panel_matches()?;
                    self.assert_hover_cycle_invariance("hover-panel-title", &before)?;
                    return Ok(res);
                }
                Ok(json!({ "skipped": true }))
            }
            NowPlayingAction::HoverPanelSubtitle => {
                if self.enabled
                    && self.panel_open
                    && let Some(key) = self.panel_subtitle_marquee_key()
                {
                    let before = self.snapshot_geometry()?;
                    let res =
                        self.hover_marquee(PANEL_TARGET, &key, "hover-panel-subtitle-unhandled")?;
                    self.panel_pointer = PanelPointer::Subtitle;
                    self.hovered_panel = Some(key);
                    self.assert_panel_matches()?;
                    self.assert_hover_cycle_invariance("hover-panel-subtitle", &before)?;
                    return Ok(res);
                }
                Ok(json!({ "skipped": true }))
            }
            NowPlayingAction::UnhoverPanel => {
                if self.enabled && self.panel_open && self.active_title().is_some() {
                    let before = self.snapshot_geometry()?;
                    let res = self.harness.hover(PANEL_TARGET, "Previous".to_owned())?;
                    self.panel_pointer = PanelPointer::Elsewhere;
                    self.hovered_panel = None;
                    self.assert_panel_matches()?;
                    let after = self.snapshot_geometry()?;
                    assert_geometry_unchanged("unhover-panel", &before, &after, false)?;
                    return Ok(res);
                }
                Ok(json!({ "skipped": true }))
            }
            NowPlayingAction::ClickPanelControl { label } => {
                let _ignored = self.fake.take_mutations();
                let res = self.harness.click(PANEL_TARGET, label.clone())?;
                if res.get("events").and_then(Value::as_u64).unwrap_or(0) > 0 {
                    self.panel_pointer = PanelPointer::Elsewhere;
                    self.hovered_panel = None;
                }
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
                    self.clear_hover();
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
                title: "A Very Long Song Title That Definitely Overflows The Panel".to_owned(),
                artist: Some("An Extraordinarily Long Artist Name".to_owned()),
                album: Some("Deluxe Anniversary Edition Album".to_owned()),
                is_playing: true,
                duration: Some(312.0),
                elapsed: Some(42.0),
            })
            .weight(3),
            Choice::exact(NowPlayingAction::SetTrack {
                title: "Music is Code you can Hear".to_owned(),
                artist: Some("DJ_Dave".to_owned()),
                album: Some("Hardcore Software".to_owned()),
                is_playing: true,
                duration: Some(214.0),
                elapsed: Some(65.0),
            })
            .weight(2),
            Choice::exact(NowPlayingAction::SetTrack {
                title: "Duality".to_owned(),
                artist: Some("Waywell".to_owned()),
                album: Some("Single".to_owned()),
                is_playing: true,
                duration: Some(187.0),
                elapsed: Some(135.0),
            })
            .weight(2),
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
            Choice::exact(NowPlayingAction::HoverBar).weight(3),
            Choice::exact(NowPlayingAction::UnhoverBar).weight(2),
            Choice::exact(NowPlayingAction::HoverPanelTitle).weight(3),
            Choice::exact(NowPlayingAction::HoverPanelSubtitle).weight(3),
            Choice::exact(NowPlayingAction::UnhoverPanel).weight(2),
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
