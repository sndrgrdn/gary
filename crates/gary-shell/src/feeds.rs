//! Ref-counted live topic feed scheduler pulling from [`gary_types::Platform`] only for active
//! subscribers, with per-topic cadence, local-time wall-aligned `clock`, and zero-copy `Arc` dedup.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gary_types::{CapabilityName, Instant, Platform, Topic, WallTime};

struct FeedEntry {
    cadence: Duration,
    next_due: Instant,
    last_value: Option<Arc<serde_json::Value>>,
}

/// Manages active live topic feeds driven by `Effect::StartTopicFeed` / `Effect::StopTopicFeed`.
#[derive(Default)]
pub struct TopicFeedScheduler {
    active: BTreeMap<Topic, FeedEntry>,
}

impl TopicFeedScheduler {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            active: BTreeMap::new(),
        }
    }

    /// Starts polling `topic` immediately (`next_due = now`) at its tuned cadence.
    pub fn start(&mut self, topic: Topic, now: Instant) {
        let cadence = Self::cadence_for(&topic);
        self.active.entry(topic).or_insert(FeedEntry {
            cadence,
            next_due: now,
            last_value: None,
        });
    }

    /// Stops polling `topic` when its last subscriber detaches.
    pub fn stop(&mut self, topic: &Topic) {
        self.active.remove(topic);
    }

    /// Number of currently running topic feeds.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.active.len()
    }

    /// Earliest instant at which any active topic feed is next due.
    #[must_use]
    pub fn next_deadline(&self) -> Option<Instant> {
        self.active.values().map(|e| e.next_due).min()
    }

    /// Samples every active topic whose deadline is `<= now`, emitting only values that changed.
    pub fn sample_due(
        &mut self,
        platform: &dyn Platform,
        now: Instant,
        wall: WallTime,
    ) -> Vec<(Topic, Arc<serde_json::Value>)> {
        let mut updates = Vec::new();
        for (topic, entry) in &mut self.active {
            if entry.next_due > now {
                continue;
            }
            if matches!(topic, Topic::Capability(tc) if tc.get() == CapabilityName::Clock) {
                // Align next clock tick to the exact next wall-clock second boundary.
                let subsec_us = wall.as_micros().rem_euclid(1_000_000) as u64;
                let rem_us = 1_000_000u64.saturating_sub(subsec_us).max(1_000);
                entry.next_due = now.saturating_add(Duration::from_micros(rem_us));
            } else {
                entry.next_due = now.saturating_add(entry.cadence);
            }
            let Some(value) = sample_topic(platform, topic, wall) else {
                continue;
            };
            if entry.last_value.as_deref() != Some(&value) {
                let shared = Arc::new(value);
                entry.last_value = Some(Arc::clone(&shared));
                updates.push((topic.clone(), shared));
            }
        }
        updates
    }

    const fn cadence_for(topic: &Topic) -> Duration {
        match topic {
            Topic::Plugin(_) => Duration::from_secs(2),
            Topic::Capability(tc) => match tc.get() {
                CapabilityName::Clock
                | CapabilityName::Audio
                | CapabilityName::Brightness
                | CapabilityName::System => Duration::from_secs(1),
                CapabilityName::Apps
                | CapabilityName::Clipboard
                | CapabilityName::Focus
                | CapabilityName::NowPlaying
                | CapabilityName::Session => Duration::from_millis(500),
                _ => Duration::from_secs(2),
            },
        }
    }
}

macro_rules! json_of {
    ($v:expr) => {
        serde_json::to_value($v).unwrap_or(serde_json::Value::Null)
    };
}

fn sample_topic(
    platform: &dyn Platform,
    topic: &Topic,
    wall: WallTime,
) -> Option<serde_json::Value> {
    let Topic::Capability(tc) = topic else {
        return None;
    };
    let val = match tc.get() {
        CapabilityName::Apps => json_of!(platform.apps_snapshot()),
        CapabilityName::Audio => json_of!(platform.audio_snapshot()),
        CapabilityName::Battery => json_of!(platform.battery_snapshot()),
        CapabilityName::Bluetooth => json_of!(platform.bluetooth_snapshot()),
        CapabilityName::Brightness => json_of!(platform.brightness_snapshot()),
        CapabilityName::Clipboard => json_of!(platform.clipboard_snapshot()),
        CapabilityName::Clock => {
            let utc_secs = wall.as_micros().div_euclid(1_000_000);
            let local_secs = utc_secs.saturating_add(i64::from(platform.local_utc_offset_secs()));
            let day_secs = local_secs.rem_euclid(86_400);
            let hour = day_secs / 3_600;
            let minute = (day_secs % 3_600) / 60;
            let second = day_secs % 60;
            let formatted = format!("{hour:02}:{minute:02}");
            serde_json::json!({
                "unix": utc_secs,
                "hour": hour,
                "minute": minute,
                "second": second,
                "text": formatted,
                "formatted": formatted,
            })
        }
        CapabilityName::Dock => json_of!(platform.dock_snapshot()),
        CapabilityName::Focus => json_of!(platform.focus_snapshot()),
        CapabilityName::NowPlaying => json_of!(platform.now_playing_snapshot()),
        CapabilityName::Screen => json_of!(platform.snapshot_displays()),
        CapabilityName::Session => json_of!(platform.session_snapshot()),
        CapabilityName::System => json_of!(platform.system_snapshot()),
        CapabilityName::WiFi => json_of!(platform.wifi_snapshot()),
        CapabilityName::Calendar => json_of!(platform.calendar_snapshot()),
        CapabilityName::Tray => json_of!(platform.tray_snapshot()),
        CapabilityName::Notifications => serde_json::json!({ "items": [] }),
        CapabilityName::ColorPicker
        | CapabilityName::Exec
        | CapabilityName::Files
        | CapabilityName::Hotkeys
        | CapabilityName::HyperKey
        | CapabilityName::MediaKeys
        | CapabilityName::MenuBar
        | CapabilityName::Network
        | CapabilityName::Notify
        | CapabilityName::Paste
        | CapabilityName::Permissions
        | CapabilityName::Power
        | CapabilityName::Toast
        | CapabilityName::Vision
        | CapabilityName::Wallpaper => return None,
    };
    Some(val)
}
