//! Direct background Open-Meteo bridge for `gary-shell`.

use std::process::Command;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use gary_config::ShellConfig;
use gary_types::{PluginId, WeatherHour, WeatherSnapshot};
use serde::Deserialize;

use crate::driver::{WakeSlot, fire_wake};

const POLL_INTERVAL: Duration = Duration::from_secs(15 * 60);
const RETRY_INTERVAL: Duration = Duration::from_secs(60);
const PRIMARY_PLUGIN_ID: &str = "gary.weather";
const FALLBACK_PLUGIN_ID: &str = "sndrgrdn.weather";
const FORECAST_POINTS: usize = 5;
const FORECAST_STEP_HOURS: usize = 3;

/// Validated location settings extracted from `shell.json`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WeatherSettings {
    pub latitude: f64,
    pub longitude: f64,
    pub place: String,
}

impl WeatherSettings {
    fn forecast_url(&self) -> String {
        format!(
            "https://api.open-meteo.com/v1/forecast?latitude={}&longitude={}&current=temperature_2m,weather_code&hourly=temperature_2m&forecast_days=2&timezone=auto",
            self.latitude, self.longitude
        )
    }
}

/// Reads weather coordinates and place name from `"gary.weather"` (falling back to `"sndrgrdn.weather"`).
pub(crate) fn weather_settings(config: &ShellConfig) -> Option<WeatherSettings> {
    let table = [PRIMARY_PLUGIN_ID, FALLBACK_PLUGIN_ID]
        .into_iter()
        .filter_map(|id| PluginId::parse(id).ok())
        .find_map(|id| config.settings.get(&id))?;
    let latitude = table.get("latitude")?.as_f64()?;
    let longitude = table.get("longitude")?.as_f64()?;
    if !latitude.is_finite()
        || !(-90.0..=90.0).contains(&latitude)
        || !longitude.is_finite()
        || !(-180.0..=180.0).contains(&longitude)
    {
        return None;
    }
    let place = table.get("place")?.as_str()?.trim();
    if place.is_empty() {
        return None;
    }
    Some(WeatherSettings {
        latitude,
        longitude,
        place: place.to_owned(),
    })
}

/// Maps a WMO weather interpretation code to a concise uppercase condition label.
#[must_use]
pub(crate) const fn wmo_condition(code: u16) -> &'static str {
    match code {
        0 => "CLEAR",
        1 | 2 => "PARTLY CLOUDY",
        3 => "OVERCAST",
        45 | 48 => "FOG",
        51 | 53 | 55 | 56 | 57 => "DRIZZLE",
        61 | 63 | 65 | 66 | 67 | 80..=82 => "RAIN",
        71 | 73 | 75 | 77 | 85 | 86 => "SNOW",
        95 | 96 | 99 => "THUNDERSTORM",
        _ => "CLOUDY",
    }
}

#[derive(Deserialize)]
struct OpenMeteoResponse {
    current: OpenMeteoCurrent,
    #[serde(default)]
    hourly: Option<OpenMeteoHourly>,
}

#[derive(Deserialize)]
struct OpenMeteoCurrent {
    #[serde(default)]
    time: String,
    temperature_2m: f32,
    weather_code: u16,
}

#[derive(Deserialize)]
struct OpenMeteoHourly {
    #[serde(default)]
    time: Vec<String>,
    #[serde(default)]
    temperature_2m: Vec<f32>,
}

fn hour_prefix(iso: &str) -> Option<&str> {
    iso.get(..13)
}

fn parse_hour_byte(iso: &str) -> Option<u8> {
    let hour: u8 = iso.get(11..13)?.parse().ok()?;
    (hour < 24).then_some(hour)
}

/// Deserializes an Open-Meteo JSON payload directly into a [`WeatherSnapshot`].
pub(crate) fn parse_open_meteo(raw: &str, place: &str) -> Option<WeatherSnapshot> {
    let resp: OpenMeteoResponse = serde_json::from_str(raw).ok()?;
    if !resp.current.temperature_2m.is_finite() {
        return None;
    }
    let hourly = resp
        .hourly
        .map(|h| pick_forecast_hours(&resp.current.time, &h))
        .unwrap_or_default();
    Some(WeatherSnapshot {
        temperature_c: resp.current.temperature_2m,
        weather_code: resp.current.weather_code,
        condition: wmo_condition(resp.current.weather_code).to_owned(),
        place: place.to_owned(),
        hourly,
    })
}

fn pick_forecast_hours(current_time: &str, hourly: &OpenMeteoHourly) -> Vec<WeatherHour> {
    let len = hourly.temperature_2m.len();
    if len == 0 {
        return Vec::new();
    }
    let start = hour_prefix(current_time)
        .and_then(|cur| {
            hourly
                .time
                .iter()
                .position(|t| hour_prefix(t).is_some_and(|p| p > cur))
        })
        .unwrap_or(1)
        .min(len);

    let mut out = Vec::with_capacity(FORECAST_POINTS);
    for step in 0..FORECAST_POINTS {
        let idx = start + step * FORECAST_STEP_HOURS;
        let Some(&temp) = hourly.temperature_2m.get(idx) else {
            break;
        };
        if !temp.is_finite() {
            continue;
        }
        let hour = hourly
            .time
            .get(idx)
            .and_then(|t| parse_hour_byte(t))
            .unwrap_or((idx % 24) as u8);
        out.push(WeatherHour {
            hour,
            temperature_c: temp,
        });
    }
    out
}

fn fetch_open_meteo(url: &str) -> Option<String> {
    let output = Command::new("/usr/bin/curl")
        .args(["-fsS", "--max-time", "10", url])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

pub(crate) struct WeatherBridge {
    settings: WeatherSettings,
    latest: Arc<Mutex<Option<WeatherSnapshot>>>,
    stop_tx: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl WeatherBridge {
    pub(crate) fn start(settings: WeatherSettings, wake: WakeSlot) -> Self {
        let latest = Arc::new(Mutex::new(None));
        let (stop_tx, stop_rx) = mpsc::channel();
        let l = Arc::clone(&latest);
        let thread_settings = settings.clone();
        let thread = thread::Builder::new()
            .name("gary-weather-bridge".to_owned())
            .spawn(move || run_loop(thread_settings, l, stop_rx, wake))
            .ok();
        Self {
            settings,
            latest,
            stop_tx: Some(stop_tx),
            thread,
        }
    }

    pub(crate) const fn settings(&self) -> &WeatherSettings {
        &self.settings
    }

    pub(crate) fn has_pending(&self) -> bool {
        let guard = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        guard.is_some()
    }

    pub(crate) fn drain(&self) -> Option<WeatherSnapshot> {
        let mut guard = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        guard.take()
    }
}

impl Drop for WeatherBridge {
    fn drop(&mut self) {
        drop(self.stop_tx.take());
        if let Some(handle) = self.thread.take() {
            drop(handle.join());
        }
    }
}

fn run_loop(
    settings: WeatherSettings,
    latest: Arc<Mutex<Option<WeatherSnapshot>>>,
    stop_rx: mpsc::Receiver<()>,
    wake: WakeSlot,
) {
    let url = settings.forecast_url();
    let mut last: Option<WeatherSnapshot> = None;

    loop {
        let mut ok = false;
        if let Some(body) = fetch_open_meteo(&url)
            && let Some(snap) = parse_open_meteo(&body, &settings.place)
        {
            ok = true;
            if last.as_ref() != Some(&snap) {
                last = Some(snap.clone());
                let prev = {
                    let mut guard = latest.lock().unwrap_or_else(PoisonError::into_inner);
                    guard.replace(snap)
                };
                drop(prev);
                fire_wake(&wake);
            }
        }
        let wait = if ok { POLL_INTERVAL } else { RETRY_INTERVAL };
        if !matches!(
            stop_rx.recv_timeout(wait),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    #[tear_pbt::test]
    fn wmo_condition_is_always_non_empty_uppercase() {
        property(gens::u16_range(0..=200), |_cx, code| {
            let cond = wmo_condition(code);
            prop_assert!(!cond.is_empty());
            prop_assert_eq!(cond, cond.to_ascii_uppercase());
        })
        .check();

        assert_eq!(wmo_condition(0), "CLEAR");
        assert_eq!(wmo_condition(2), "PARTLY CLOUDY");
        assert_eq!(wmo_condition(3), "OVERCAST");
        assert_eq!(wmo_condition(45), "FOG");
        assert_eq!(wmo_condition(53), "DRIZZLE");
        assert_eq!(wmo_condition(61), "RAIN");
        assert_eq!(wmo_condition(73), "SNOW");
        assert_eq!(wmo_condition(95), "THUNDERSTORM");
    }

    #[tear_pbt::test]
    fn parse_open_meteo_picks_five_three_hour_points_and_rejects_bad_json() {
        let g = gens::tuple((
            gens::u8_range(0..=23),
            gens::constant_from([0u16, 1, 2, 3, 45, 51, 61, 71, 80, 95]),
            gens::i16_range(-30..=45),
        ));
        property(g, |_cx, (cur_hour, code, base_temp)| {
            let mut times = Vec::with_capacity(48);
            let mut temps = Vec::with_capacity(48);
            for h in 0u32..48 {
                let day = if h < 24 { 21 } else { 22 };
                times.push(format!("2026-12-{day:02}T{:02}:00", h % 24));
                temps.push(f32::from(base_temp) - (h as f32) * 0.25);
            }
            let raw = serde_json::json!({
                "current": {
                    "time": format!("2026-12-21T{cur_hour:02}:45"),
                    "temperature_2m": f32::from(base_temp),
                    "weather_code": code,
                },
                "hourly": {
                    "time": times,
                    "temperature_2m": temps,
                },
            })
            .to_string();
            let snap = parse_open_meteo(&raw, "Leeuwarden").expect("valid open-meteo json");
            prop_assert_eq!(snap.temperature_c, f32::from(base_temp));
            prop_assert_eq!(snap.weather_code, code);
            prop_assert_eq!(snap.condition, wmo_condition(code));
            prop_assert_eq!(snap.place, "Leeuwarden");
            prop_assert_eq!(snap.hourly.len(), FORECAST_POINTS);
            prop_assert_eq!(snap.hourly[0].hour, (cur_hour + 1) % 24);
            prop_assert_eq!(snap.hourly[1].hour, (cur_hour + 4) % 24);
            prop_assert_eq!(snap.hourly[4].hour, (cur_hour + 13) % 24);
        })
        .check();

        assert!(parse_open_meteo("{not json", "Leeuwarden").is_none());
        assert!(
            parse_open_meteo(
                r#"{"current":{"temperature_2m":null,"weather_code":0}}"#,
                "X"
            )
            .is_none()
        );
    }

    #[tear_pbt::test]
    fn weather_settings_prefers_gary_and_falls_back_to_sndrgrdn() {
        let primary = ShellConfig::parse_json(
            r#"{
                "settings": {
                    "gary.weather": { "latitude": 53.2, "longitude": 5.8, "place": "Leeuwarden" },
                    "sndrgrdn.weather": { "latitude": 52.3, "longitude": 4.9, "place": "Amsterdam" }
                }
            }"#,
        )
        .expect("primary cfg");
        let parsed = weather_settings(&primary).expect("settings");
        assert_eq!(parsed.place, "Leeuwarden");

        let fallback = ShellConfig::parse_json(
            r#"{
                "settings": {
                    "sndrgrdn.weather": { "latitude": 52.3, "longitude": 4.9, "place": " Amsterdam " }
                }
            }"#,
        )
        .expect("fallback cfg");
        let parsed_fb = weather_settings(&fallback).expect("fallback settings");
        assert_eq!(parsed_fb.place, "Amsterdam");

        let bad_lat = ShellConfig::parse_json(
            r#"{ "settings": { "gary.weather": { "latitude": 95.0, "longitude": 5.8, "place": "Mars" } } }"#,
        )
        .expect("bad cfg");
        assert!(weather_settings(&bad_lat).is_none());
    }
}
