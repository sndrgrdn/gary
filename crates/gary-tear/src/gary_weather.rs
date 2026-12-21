//! Synchronous zero-wait Tear model for the built-in `gary.weather` plugin.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gary_core::Event;
use gary_plugin_sdk::ui::{SparklineProps, UiNode};
use gary_shell::ui_lower::{RenderOptions, render_tree_to_el};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    CapabilityName, Platform, Topic, TopicCapability, TopicPayload, WallTime, WeatherHour,
    WeatherSnapshot,
};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{El, ElementInfo, Env, Runtime, col};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::plugin_harness::PluginHarness;
use crate::ui_check::{PANEL_SHADOW_PAD, VisualOpts, dark_tokens};

const WEATHER_ID: &str = "gary.weather";
const BAR_TARGET: &str = "builtin.bar";
const PANEL_TARGET: &str = "gary.weather:main";

static MATRIX_CHECKED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum WeatherAction {
    PublishForecast {
        temp_c: Option<f32>,
        weather_code: u16,
        condition: String,
        place: String,
        hourly_count: usize,
    },
    ClickBar,
    SetEnabled {
        enabled: bool,
    },
}

fn shell_config_json(enabled: bool) -> String {
    if enabled {
        format!(r#"{{ "enabled": ["{WEATHER_ID}"], "bar": {{ "right": ["{WEATHER_ID}"] }} }}"#)
    } else {
        r#"{ "enabled": [] }"#.to_owned()
    }
}

fn build_snapshot(
    temp_c: f32,
    weather_code: u16,
    condition: String,
    place: String,
    hourly_count: usize,
) -> WeatherSnapshot {
    let hourly = (0..hourly_count)
        .map(|i| WeatherHour {
            hour: ((14 + i * 3) % 24) as u8,
            temperature_c: temp_c - 1.0 - (i as f32),
        })
        .collect();
    WeatherSnapshot {
        temperature_c: temp_c,
        weather_code,
        condition,
        place,
        hourly,
    }
}

fn expected_temp_c(temp_c: f32) -> String {
    if temp_c.is_finite() {
        format!("{}°C", temp_c.round().clamp(-999.0, 999.0) as i32)
    } else {
        "--°C".to_owned()
    }
}

pub struct WeatherApp {
    harness: PluginHarness,
    enabled: bool,
    panel_open: bool,
    snapshot: Option<WeatherSnapshot>,
}

fn assert_sparkline_geometry(
    elements: &[ElementInfo],
    expect_present: bool,
    tag: &str,
) -> Result<(), Failure> {
    let sparkline = elements
        .iter()
        .find(|el| el.role == "image" && el.rect[2] >= 100.0 && el.rect[3] >= 40.0);
    if sparkline.is_some() != expect_present {
        return Err(Failure::mismatch(
            format!("{tag}/sparkline-presence"),
            expect_present,
            sparkline.is_some(),
        ));
    }
    if let Some(el) = sparkline {
        let [_, _, w, h] = el.rect;
        if !(240.0..=280.0).contains(&w) || !(60.0..=76.0).contains(&h) {
            return Err(Failure::assert(
                "weather-sparkline-bounds",
                format!("{tag}: unexpected sparkline size {w}x{h}"),
            ));
        }
    }
    Ok(())
}

fn check_sparkline_plateau_and_fill_pixels() -> Result<(), Failure> {
    struct SparkState {
        tokens: gary_ui::ThemeTokens,
        root: UiNode,
    }
    fn view(s: &SparkState, _cx: &mut rune::Cx<SparkState>) -> El {
        col()
            .w_full()
            .h_full()
            .items_start()
            .child(render_tree_to_el(
                &s.tokens,
                &s.root,
                RenderOptions::default(),
            ))
    }

    let root = UiNode::Sparkline(SparklineProps {
        values: vec![7.0, 5.0, 5.0, 5.0, 5.0],
        width: 268.0,
        height: 68.0,
    });
    let mut rt = Runtime::new(
        SparkState {
            tokens: dark_tokens(),
            root,
        },
        view,
        (268.0, 68.0),
        Env::new(true, 2.0),
    );
    rt.transparent = true;
    rt.settle_all();
    let _ = rt.frame(0.0);
    let gpu = Gpu::headless();
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let target = Offscreen::new(&gpu.device, 536, 136);
    renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
    let buf = target.read(&gpu.device);
    let alpha_at = |x: usize, y: usize| buf[(y * 536 + x) * 4 + 3];

    // Values [7, 5, 5, 5, 5] with MIN_SPARKLINE_SPAN=4.0 map 5.0 to y = 6 + 56 * 0.75 = 48pt (96px).
    let mut stroke_hits = 0usize;
    let mut fill_hits = 0usize;
    let mut overshoot_hits = 0usize;
    for x in 320..500 {
        if (92..=100).any(|y| alpha_at(x, y) >= 150) {
            stroke_hits += 1;
        }
        // Soft area gradient below the plateau stroke must stay translucent, never a wobbling stroke.
        let below_max = (108..=130).map(|y| alpha_at(x, y)).max().unwrap_or(0);
        if (4..=100).contains(&below_max) {
            fill_hits += 1;
        }
        if (104..=135).any(|y| alpha_at(x, y) >= 140) {
            overshoot_hits += 1;
        }
    }
    if stroke_hits < 120 {
        return Err(Failure::assert(
            "weather-sparkline-stroke-missing",
            format!("expected solid plateau stroke along y=96px, got {stroke_hits} hits"),
        ));
    }
    if fill_hits < 120 {
        return Err(Failure::assert(
            "weather-sparkline-fill-missing",
            format!("expected translucent area fill below plateau stroke, got {fill_hits} hits"),
        ));
    }
    if overshoot_hits > 0 {
        return Err(Failure::assert(
            "weather-sparkline-overshoot",
            format!("monotonic plateau overshot below y=5.0 baseline ({overshoot_hits} cols)"),
        ));
    }
    Ok(())
}

fn check_visual_matrix() -> Result<(), Failure> {
    check_sparkline_plateau_and_fill_pixels()?;
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    let mut harness = PluginHarness::boot(
        "weather-mx",
        &shell_config_json(true),
        platform,
        4647,
        |_| Ok(()),
    )?;
    let empty_opts = VisualOpts::panel(PANEL_SHADOW_PAD).allow_empty(true);
    let _ = harness.check_bar_and_panel_visuals(WEATHER_ID, Some("main"), &empty_opts)?;

    let tc = TopicCapability::try_new(CapabilityName::Weather)
        .ok_or_else(|| Failure::assert("weather-cap", "weather capability has no topic"))?;
    let cases = [
        (
            "hourly-5-normal",
            build_snapshot(
                7.0,
                2,
                "PARTLY CLOUDY".to_owned(),
                "LEEUWARDEN".to_owned(),
                5,
            ),
        ),
        (
            "hourly-0-clear",
            build_snapshot(21.8, 0, "CLEAR".to_owned(), "UTRECHT".to_owned(), 0),
        ),
        (
            "hourly-1-rain",
            build_snapshot(12.2, 61, "RAIN".to_owned(), "GRONINGEN".to_owned(), 1),
        ),
        (
            "negative-double-digit",
            build_snapshot(-12.4, 71, "SNOW".to_owned(), "OSLO".to_owned(), 5),
        ),
        (
            "hot-double-digit",
            build_snapshot(34.8, 0, "HEAT WAVE".to_owned(), "SEVILLE".to_owned(), 5),
        ),
        (
            "long-city-condition",
            build_snapshot(
                18.6,
                95,
                "THUNDERSTORMS WITH HEAVY RAIN".to_owned(),
                "S-HERTOGENBOSCH-NOORD".to_owned(),
                5,
            ),
        ),
        (
            "stale-nan-temp",
            build_snapshot(f32::NAN, 3, "STALE".to_owned(), "OFFLINE".to_owned(), 0),
        ),
    ];
    let panel_opts = VisualOpts::panel(PANEL_SHADOW_PAD);
    for (tag, snap) in cases {
        let expect_sparkline = snap.hourly.len() >= 2;
        harness.now_ms += 10;
        let now = harness.now();
        harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::Weather(Arc::new(snap)),
            },
        );
        harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
        let els = harness.check_bar_and_panel_visuals(WEATHER_ID, Some("main"), &panel_opts)?;
        assert_sparkline_geometry(&els, expect_sparkline, tag)?;
    }
    Ok(())
}

impl WeatherApp {
    fn open() -> Result<Self, Failure> {
        if !MATRIX_CHECKED.load(Ordering::Relaxed) {
            check_visual_matrix()?;
            MATRIX_CHECKED.store(true, Ordering::Relaxed);
        }
        let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
        let harness =
            PluginHarness::boot("weather", &shell_config_json(true), platform, 4646, |_| {
                Ok(())
            })?;
        Ok(Self {
            harness,
            enabled: true,
            panel_open: false,
            snapshot: None,
        })
    }

    fn publish_weather(&mut self, snap: WeatherSnapshot) -> Result<(), Failure> {
        let tc = TopicCapability::try_new(CapabilityName::Weather)
            .ok_or_else(|| Failure::assert("weather-cap", "weather capability has no topic"))?;
        self.harness.now_ms += 10;
        let now = self.harness.now();
        self.harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::Weather(Arc::new(snap)),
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
            .any(|el| el.get("label").and_then(Value::as_str) == Some("Weather"));
        let expect_pill = self.enabled && self.snapshot.is_some();
        if has_pill != expect_pill {
            return Err(Failure::mismatch("bar-pill", expect_pill, has_pill));
        }
        if let Some(snap) = self.snapshot.as_ref().filter(|_| self.enabled) {
            let expected = expected_temp_c(snap.temperature_c);
            let has_text = elements
                .iter()
                .any(|el| el.get("text").and_then(Value::as_str) == Some(expected.as_str()));
            if !has_text {
                return Err(Failure::assert(
                    "missing-bar-temp",
                    format!("expected bar temperature {expected:?}"),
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
        match self.snapshot.as_ref() {
            Some(snap) => {
                let temp = expected_temp_c(snap.temperature_c);
                let has_temp = elements
                    .iter()
                    .any(|el| el.get("text").and_then(Value::as_str) == Some(temp.as_str()));
                if !has_temp {
                    return Err(Failure::assert(
                        "missing-panel-temp",
                        format!("expected panel temperature {temp:?}"),
                    ));
                }
                let subtitle = format!(
                    "{} · {}",
                    snap.condition.to_ascii_uppercase(),
                    snap.place.to_ascii_uppercase()
                );
                let has_sub = elements
                    .iter()
                    .any(|el| el.get("text").and_then(Value::as_str) == Some(subtitle.as_str()));
                if !has_sub {
                    return Err(Failure::assert(
                        "missing-panel-subtitle",
                        format!("expected subtitle {subtitle:?}"),
                    ));
                }
                for h in snap.hourly.iter().take(5) {
                    let hour_str = format!("{:02}", h.hour % 24);
                    let has_hour = elements.iter().any(|el| {
                        el.get("text").and_then(Value::as_str) == Some(hour_str.as_str())
                    });
                    if !has_hour {
                        return Err(Failure::assert(
                            "missing-forecast-hour",
                            format!("expected hour {hour_str:?}"),
                        ));
                    }
                }
            }
            None => {
                let has_empty = elements.iter().any(|el| {
                    el.get("text").and_then(Value::as_str) == Some("Weather unavailable")
                });
                if !has_empty {
                    return Err(Failure::assert(
                        "missing-empty-state",
                        "expected 'Weather unavailable' in panel",
                    ));
                }
            }
        }
        Ok(())
    }

    fn apply(&mut self, action: WeatherAction) -> Result<Value, Failure> {
        match action {
            WeatherAction::PublishForecast {
                temp_c,
                weather_code,
                condition,
                place,
                hourly_count,
            } => {
                let temp_c = temp_c.unwrap_or(f32::NAN);
                let snap = build_snapshot(temp_c, weather_code, condition, place, hourly_count);
                self.snapshot = Some(snap.clone());
                self.publish_weather(snap)?;
                self.assert_bar_matches()?;
                self.assert_panel_matches()?;
                if self.enabled && self.panel_open {
                    let expect_sparkline =
                        self.snapshot.as_ref().is_some_and(|s| s.hourly.len() >= 2);
                    let els = self.harness.check_surface_layout(
                        WEATHER_ID,
                        "main",
                        crate::ui_check::PANEL_VIEWPORT,
                        &VisualOpts::panel(PANEL_SHADOW_PAD),
                    )?;
                    assert_sparkline_geometry(&els, expect_sparkline, "step")?;
                }
                Ok(json!({ "published": true, "hourly": hourly_count }))
            }
            WeatherAction::ClickBar => {
                let res = self.harness.click(BAR_TARGET, "Weather".to_owned())?;
                if self.enabled && self.snapshot.is_some() {
                    self.panel_open = !self.panel_open;
                    self.assert_panel_matches()?;
                }
                Ok(res)
            }
            WeatherAction::SetEnabled { enabled } => {
                self.enabled = enabled;
                if !enabled {
                    self.panel_open = false;
                }
                self.harness.reload_config(&shell_config_json(enabled))?;
                if enabled && let Some(snap) = self.snapshot.clone() {
                    self.publish_weather(snap)?;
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

struct WeatherHost;

impl Host for WeatherHost {
    type App = WeatherApp;
    type Action = WeatherAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<WeatherApp, Failure> {
        WeatherApp::open()
    }

    fn act(
        &self,
        app: &mut WeatherApp,
        action: WeatherAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &WeatherApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "enabled": app.enabled,
            "panelOpen": app.panel_open,
            "hasSnapshot": app.snapshot.is_some(),
        }))
    }
}

pub struct GaryWeatherTest;

impl Test for GaryWeatherTest {
    type State = ();
    type Action = WeatherAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-weather".to_owned(),
            description: Some(
                "gary.weather menu bar item and forecast panel: synchronous topic updates, toggle panel, empty hourly fallback, enable/disable"
                    .to_owned(),
            ),
            max_steps: Some(12),
            bug: None,
            services: None,
            hosts: vec!["weather".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("weather", WeatherHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<WeatherAction>> {
        vec![
            Choice::exact(WeatherAction::PublishForecast {
                temp_c: Some(7.0),
                weather_code: 2,
                condition: "PARTLY CLOUDY".to_owned(),
                place: "LEEUWARDEN".to_owned(),
                hourly_count: 5,
            })
            .weight(3),
            Choice::exact(WeatherAction::PublishForecast {
                temp_c: Some(-12.4),
                weather_code: 71,
                condition: "SNOW".to_owned(),
                place: "OSLO".to_owned(),
                hourly_count: 5,
            })
            .weight(2),
            Choice::exact(WeatherAction::PublishForecast {
                temp_c: Some(18.6),
                weather_code: 95,
                condition: "THUNDERSTORMS WITH HEAVY RAIN".to_owned(),
                place: "S-HERTOGENBOSCH-NOORD".to_owned(),
                hourly_count: 5,
            }),
            Choice::exact(WeatherAction::PublishForecast {
                temp_c: None,
                weather_code: 3,
                condition: "STALE".to_owned(),
                place: "OFFLINE".to_owned(),
                hourly_count: 0,
            }),
            Choice::exact(WeatherAction::PublishForecast {
                temp_c: Some(21.8),
                weather_code: 0,
                condition: "CLEAR".to_owned(),
                place: "UTRECHT".to_owned(),
                hourly_count: 0,
            }),
            Choice::exact(WeatherAction::PublishForecast {
                temp_c: Some(12.2),
                weather_code: 61,
                condition: "RAIN".to_owned(),
                place: "GRONINGEN".to_owned(),
                hourly_count: 1,
            }),
            Choice::exact(WeatherAction::ClickBar).weight(3),
            Choice::exact(WeatherAction::SetEnabled { enabled: false }),
            Choice::exact(WeatherAction::SetEnabled { enabled: true }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: WeatherAction) -> Result<(), Failure> {
        w.send("weather", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<WeatherApp>("weather");
        app.harness.check_plugin_invariants(WEATHER_ID, app.enabled)
    }
}
