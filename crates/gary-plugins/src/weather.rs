//! Built-in `gary.weather` plugin: menu bar temperature pill and 3-hour forecast panel.

use gary_plugin_sdk::{
    Align, CapabilityName, Effect, GaryPlugin, Icon, Input, Justify, Label, MenuBarItem, Never,
    PluginPresence, Stack, Surface, Symbol, Tone, TopicCapability, Topics, Ui, Weight,
};

const WEATHER_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Weather) {
    Some(cap) => cap,
    None => panic!("weather publishes a topic"),
};

const PANEL_WIDTH: f32 = 296.0;
const SPARKLINE_WIDTH: f32 = 268.0;
const SPARKLINE_HEIGHT: f32 = 68.0;
const FORECAST_COLUMNS: usize = 5;

/// UI actions emitted by [`WeatherPlugin`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeatherEvent {
    TogglePanel,
}

/// Maps a WMO weather interpretation code to its SDK weather icon.
#[must_use]
pub const fn weather_icon(code: u16) -> Icon {
    match code {
        0 => Icon::SunMax,
        1 | 2 => Icon::CloudSun,
        3 => Icon::Cloud,
        45 | 48 => Icon::CloudFog,
        51 | 53 | 55 | 56 | 57 | 61 | 63 | 65 | 66 | 67 | 80..=82 => Icon::CloudRain,
        71 | 73 | 75 | 77 | 85 | 86 => Icon::CloudSnow,
        95 | 96 | 99 => Icon::CloudBolt,
        _ => Icon::Cloud,
    }
}

fn round_temp_c(raw: f32) -> Option<i32> {
    if !raw.is_finite() {
        return None;
    }
    let rounded = raw.round().clamp(-999.0, 999.0) as i32;
    Some(rounded)
}

fn format_temp_c(raw: f32) -> String {
    match round_temp_c(raw) {
        Some(t) => format!("{t}°C"),
        None => "--°C".to_owned(),
    }
}

fn format_temp_short(raw: f32) -> String {
    match round_temp_c(raw) {
        Some(t) => format!("{t}°"),
        None => "--°".to_owned(),
    }
}

fn sentence_case(s: &str) -> String {
    let trimmed = s.trim();
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(trimmed.len());
    out.extend(first.to_uppercase());
    out.extend(chars.flat_map(char::to_lowercase));
    out
}

fn format_subtitle(condition: &str, place: &str) -> String {
    let cond = sentence_case(condition);
    let city = place.trim();
    match (cond.is_empty(), city.is_empty()) {
        (false, false) => format!("{cond} · {city}"),
        (false, true) => cond,
        (true, false) => city.to_owned(),
        (true, true) => String::new(),
    }
}

/// Stateless menu bar item and forecast panel displaying snapshots from the `weather` topic.
pub struct WeatherPlugin;

impl GaryPlugin for WeatherPlugin {
    type State = ();
    type Event = WeatherEvent;
    type Timer = Never;

    const ID: &'static str = "gary.weather";
    const NAME: &'static str = "Weather";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [TopicCapability] = &[WEATHER_TOPIC];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        ((), Vec::new())
    }

    fn step(
        state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        let effects = match input {
            Input::Action(WeatherEvent::TogglePanel) => vec![Effect::SurfaceToggle(Surface::Panel)],
            Input::Surface(_)
            | Input::AsyncCompleted { .. }
            | Input::Topic(_)
            | Input::MediaKey(_) => Vec::new(),
            Input::TimerFired(timer) => match timer {},
        };
        (state, effects)
    }

    fn render(_state: &Self::State, surface: Surface, topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                let Some(weather) = topics.weather.as_deref() else {
                    return;
                };
                ui.menu_bar_item(
                    MenuBarItem::new("Weather").on_press(WeatherEvent::TogglePanel),
                    |ui| {
                        ui.symbol(
                            Symbol::new(weather_icon(weather.weather_code))
                                .size(13.5)
                                .tone(Tone::FgSecondary),
                        );
                        ui.label(
                            Label::new(format_temp_c(weather.temperature_c))
                                .size(12.5)
                                .tabular()
                                .tone(Tone::FgSecondary),
                        );
                    },
                );
            }
            Surface::Panel => {
                ui.panel(PANEL_WIDTH, |ui| {
                    let Some(weather) = topics.weather.as_deref() else {
                        ui.empty_state(Icon::Cloud, "Weather unavailable");
                        return;
                    };
                    let subtitle = format_subtitle(&weather.condition, &weather.place);
                    ui.row(Stack::gap(12.0).align(Align::Center), |ui| {
                        ui.symbol(
                            Symbol::new(weather_icon(weather.weather_code))
                                .size(34.0)
                                .tone(Tone::Fg),
                        );
                        ui.col(Stack::gap(2.0), |ui| {
                            ui.label(
                                Label::new(format_temp_c(weather.temperature_c))
                                    .size(24.0)
                                    .weight(Weight::Semibold)
                                    .tabular()
                                    .tone(Tone::Fg),
                            );
                            if !subtitle.is_empty() {
                                ui.label(Label::new(subtitle).size(11.5).tone(Tone::FgMuted));
                            }
                        });
                    });

                    if weather.hourly.len() >= 2 {
                        let temps: Vec<f32> =
                            weather.hourly.iter().map(|h| h.temperature_c).collect();
                        ui.sparkline(temps, SPARKLINE_WIDTH, SPARKLINE_HEIGHT);
                    }

                    if !weather.hourly.is_empty() {
                        ui.row(
                            Stack::gap(0.0)
                                .align(Align::Center)
                                .justify(Justify::Between),
                            |ui| {
                                for hour in weather.hourly.iter().take(FORECAST_COLUMNS) {
                                    ui.col(Stack::gap(2.0).align(Align::Center), |ui| {
                                        ui.label(
                                            Label::new(format_temp_short(hour.temperature_c))
                                                .size(12.5)
                                                .weight(Weight::Medium)
                                                .tabular()
                                                .align(Align::Center)
                                                .tone(Tone::Fg),
                                        );
                                        ui.label(
                                            Label::new(format!("{:02}", hour.hour % 24))
                                                .size(11.5)
                                                .tabular()
                                                .align(Align::Center)
                                                .tone(Tone::FgMuted),
                                        );
                                    });
                                }
                            },
                        );
                    }
                });
            }
            Surface::Osd => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use gary_plugin_sdk::testing::Harness;
    use gary_plugin_sdk::{
        HostEffect, TopicPayload, UiEvent, UiNode, WeatherHour, WeatherSnapshot,
    };
    use tear_pbt::prelude::*;

    #[tear_pbt::test]
    fn wmo_icon_mapping_covers_all_standard_groups() {
        assert_eq!(weather_icon(0), Icon::SunMax);
        assert_eq!(weather_icon(1), Icon::CloudSun);
        assert_eq!(weather_icon(2), Icon::CloudSun);
        assert_eq!(weather_icon(3), Icon::Cloud);
        assert_eq!(weather_icon(45), Icon::CloudFog);
        assert_eq!(weather_icon(48), Icon::CloudFog);
        assert_eq!(weather_icon(51), Icon::CloudRain);
        assert_eq!(weather_icon(63), Icon::CloudRain);
        assert_eq!(weather_icon(81), Icon::CloudRain);
        assert_eq!(weather_icon(71), Icon::CloudSnow);
        assert_eq!(weather_icon(86), Icon::CloudSnow);
        assert_eq!(weather_icon(95), Icon::CloudBolt);
        assert_eq!(weather_icon(99), Icon::CloudBolt);

        property(gens::u16_range(0..=150), |_cx, code| {
            let icon = weather_icon(code);
            prop_assert!(matches!(
                icon,
                Icon::SunMax
                    | Icon::CloudSun
                    | Icon::Cloud
                    | Icon::CloudFog
                    | Icon::CloudRain
                    | Icon::CloudSnow
                    | Icon::CloudBolt
            ));
        })
        .check();
    }

    #[tear_pbt::test]
    fn bar_panel_rendering_empty_hourly_and_hostile_floats() {
        let hostile_temp = gens::constant_from([
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -0.0,
            -0.4,
            -12.6,
            6.8,
            1e9,
        ]);
        let g = gens::tuple((
            hostile_temp.clone(),
            gens::constant_from([0u16, 2, 3, 45, 61, 71, 95]),
            gens::vec(gens::tuple((gens::u8_range(0..=30), hostile_temp)), 0..=6),
        ));
        property(g, |_cx, (temp_c, code, hours)| {
            let mut h = Harness::<WeatherPlugin>::new();
            prop_assert_eq!(h.render(Surface::MenuBarItem), None);
            let empty_panel = h.render(Surface::Panel).expect("panel tree");
            prop_assert!(
                empty_panel
                    .find_map(&mut |n| matches!(n, UiNode::EmptyState(_)).then_some(()))
                    .is_some()
            );

            let hourly: Vec<WeatherHour> = hours
                .into_iter()
                .map(|(hour, temperature_c)| WeatherHour {
                    hour,
                    temperature_c,
                })
                .collect();
            let hourly_len = hourly.len();
            h.try_topic(TopicPayload::Weather(Arc::new(WeatherSnapshot {
                temperature_c: temp_c,
                weather_code: code,
                condition: "partly cloudy".to_owned(),
                place: "Leeuwarden".to_owned(),
                hourly,
            })))
            .expect("topic");

            let bar = h.render(Surface::MenuBarItem).expect("bar tree");
            let expected_temp = format_temp_c(temp_c);
            prop_assert!(
                bar.find_map(&mut |n| {
                    matches!(n, UiNode::Label(l) if l.text == expected_temp).then_some(())
                })
                .is_some()
            );
            prop_assert!(
                bar.find_map(&mut |n| {
                    matches!(n, UiNode::Symbol(s) if s.icon == weather_icon(code)).then_some(())
                })
                .is_some()
            );
            let press = bar
                .find_map(&mut |n| {
                    if let UiNode::MenuBarItem(p) = n
                        && p.label == "Weather"
                    {
                        p.on_press
                    } else {
                        None
                    }
                })
                .expect("weather bar press");
            h.dispatch_ui(UiEvent::Press(press));
            h.observe(&[HostEffect::SurfaceToggle(Surface::Panel)]);

            let panel = h.render(Surface::Panel).expect("panel tree");
            let has_sparkline = panel
                .find_map(&mut |n| matches!(n, UiNode::Sparkline(_)).then_some(()))
                .is_some();
            prop_assert_eq!(has_sparkline, hourly_len >= 2);
            let has_subtitle = panel
                .find_map(&mut |n| {
                    matches!(n, UiNode::Label(l) if l.text == "Partly cloudy · Leeuwarden")
                        .then_some(())
                })
                .is_some();
            prop_assert!(has_subtitle);
            if temp_c.is_finite() {
                prop_assert!(expected_temp != "-0°C");
            } else {
                prop_assert_eq!(expected_temp, "--°C");
            }
        })
        .check();
    }
}
