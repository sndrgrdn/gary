//! Typed state-hub topic payloads and pure JSON conversion.

use std::sync::Arc;

use serde::{Deserialize, Serialize, Serializer};

use crate::agents::AgentsSnapshot;
use crate::platform::{
    AudioSnapshot, AwakeMode, BatterySnapshot, BluetoothSnapshot, BrightnessSnapshot,
    CalendarSnapshot, FocusSnapshot, NowPlayingSnapshot, WeatherSnapshot, WifiSnapshot, WmSnapshot,
};

/// Wall-clock snapshot published on the `clock` topic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockSnapshot {
    pub unix: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    #[serde(default)]
    pub utc_offset_secs: i32,
    pub text: Arc<str>,
    pub formatted: Arc<str>,
}

/// Typed payload for a built-in capability topic.
#[derive(Debug, Clone, PartialEq)]
pub enum TopicPayload {
    Agents(Arc<AgentsSnapshot>),
    Audio(Arc<AudioSnapshot>),
    Battery(Arc<BatterySnapshot>),
    Bluetooth(Arc<BluetoothSnapshot>),
    Brightness(Arc<BrightnessSnapshot>),
    Calendar(Arc<CalendarSnapshot>),
    Clock(ClockSnapshot),
    Focus(Arc<FocusSnapshot>),
    NowPlaying(Arc<NowPlayingSnapshot>),
    Power(AwakeMode),
    Weather(Arc<WeatherSnapshot>),
    Wifi(Arc<WifiSnapshot>),
    Wm(Arc<WmSnapshot>),
    Json(Arc<serde_json::Value>),
}

impl Serialize for TopicPayload {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Agents(value) => value.as_ref().serialize(serializer),
            Self::Audio(value) => value.as_ref().serialize(serializer),
            Self::Battery(value) => value.as_ref().serialize(serializer),
            Self::Bluetooth(value) => value.as_ref().serialize(serializer),
            Self::Brightness(value) => value.as_ref().serialize(serializer),
            Self::Calendar(value) => value.as_ref().serialize(serializer),
            Self::Clock(value) => value.serialize(serializer),
            Self::Focus(value) => value.as_ref().serialize(serializer),
            Self::NowPlaying(value) => value.as_ref().serialize(serializer),
            Self::Power(mode) => mode.serialize(serializer),
            Self::Weather(value) => value.as_ref().serialize(serializer),
            Self::Wifi(value) => value.as_ref().serialize(serializer),
            Self::Wm(value) => value.as_ref().serialize(serializer),
            Self::Json(value) => value.as_ref().serialize(serializer),
        }
    }
}

impl TopicPayload {
    /// Serializes this payload into a JSON value with its exact topic wire shape.
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }
}

impl From<Arc<serde_json::Value>> for TopicPayload {
    fn from(value: Arc<serde_json::Value>) -> Self {
        Self::Json(value)
    }
}

impl From<serde_json::Value> for TopicPayload {
    fn from(value: serde_json::Value) -> Self {
        Self::Json(Arc::new(value))
    }
}
