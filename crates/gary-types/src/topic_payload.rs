//! Typed state-hub topic payloads and pure JSON conversion.

use std::sync::Arc;

use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};

use crate::geometry::DisplayInfo;
use crate::platform::{
    AppsSnapshot, AudioSnapshot, AwakeMode, BatterySnapshot, BluetoothSnapshot, BrightnessSnapshot,
    ClipboardSnapshot, DockSnapshot, FocusSnapshot, NowPlayingSnapshot, SessionSnapshot,
    SystemSnapshot, WeatherSnapshot, WifiSnapshot, WmSnapshot,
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
    Apps(Arc<AppsSnapshot>),
    Audio(Arc<AudioSnapshot>),
    Battery(Arc<BatterySnapshot>),
    Bluetooth(Arc<BluetoothSnapshot>),
    Brightness(Arc<BrightnessSnapshot>),
    Clipboard(Arc<ClipboardSnapshot>),
    Clock(ClockSnapshot),
    Dock(Arc<DockSnapshot>),
    Focus(Arc<FocusSnapshot>),
    NotificationsEmpty,
    NowPlaying(Arc<NowPlayingSnapshot>),
    Power(AwakeMode),
    Screen(Arc<Vec<DisplayInfo>>),
    Session(Arc<SessionSnapshot>),
    System(Arc<SystemSnapshot>),
    Weather(Arc<WeatherSnapshot>),
    Wifi(Arc<WifiSnapshot>),
    Wm(Arc<WmSnapshot>),
    Json(Arc<serde_json::Value>),
}

const EMPTY_ITEMS: [(); 0] = [];

impl Serialize for TopicPayload {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Apps(value) => value.as_ref().serialize(serializer),
            Self::Audio(value) => value.as_ref().serialize(serializer),
            Self::Battery(value) => value.as_ref().serialize(serializer),
            Self::Bluetooth(value) => value.as_ref().serialize(serializer),
            Self::Brightness(value) => value.as_ref().serialize(serializer),
            Self::Clipboard(value) => value.as_ref().serialize(serializer),
            Self::Clock(value) => value.serialize(serializer),
            Self::Dock(value) => value.as_ref().serialize(serializer),
            Self::Focus(value) => value.as_ref().serialize(serializer),
            Self::NotificationsEmpty => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("items", &EMPTY_ITEMS)?;
                map.end()
            }
            Self::NowPlaying(value) => value.as_ref().serialize(serializer),
            Self::Power(mode) => mode.serialize(serializer),
            Self::Screen(value) => value.as_ref().serialize(serializer),
            Self::Session(value) => value.as_ref().serialize(serializer),
            Self::System(value) => value.as_ref().serialize(serializer),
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
