//! Synchronous zero-wait Tear model for the built-in `gary.weather` plugin.

use std::sync::Arc;

use gary_core::Event;
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    CapabilityName, Platform, Topic, TopicCapability, TopicPayload, WallTime, WeatherHour,
    WeatherSnapshot,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::plugin_harness::PluginHarness;

const WEATHER_ID: &str = "gary.weather";
const BAR_TARGET: &str = "builtin.bar";
const PANEL_TARGET: &str = "gary.weather:main";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum WeatherAction {
    PublishForecast {
        temp_c: f32,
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

impl WeatherApp {
    fn open() -> Result<Self, Failure> {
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
                let snap = build_snapshot(temp_c, weather_code, condition, place, hourly_count);
                self.snapshot = Some(snap.clone());
                self.publish_weather(snap)?;
                self.assert_bar_matches()?;
                self.assert_panel_matches()?;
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
                temp_c: 7.0,
                weather_code: 2,
                condition: "PARTLY CLOUDY".to_owned(),
                place: "LEEUWARDEN".to_owned(),
                hourly_count: 5,
            })
            .weight(3),
            Choice::exact(WeatherAction::PublishForecast {
                temp_c: -2.4,
                weather_code: 71,
                condition: "SNOW".to_owned(),
                place: "OSLO".to_owned(),
                hourly_count: 5,
            })
            .weight(2),
            Choice::exact(WeatherAction::PublishForecast {
                temp_c: 21.8,
                weather_code: 0,
                condition: "CLEAR".to_owned(),
                place: "UTRECHT".to_owned(),
                hourly_count: 0,
            }),
            Choice::exact(WeatherAction::PublishForecast {
                temp_c: 12.2,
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
