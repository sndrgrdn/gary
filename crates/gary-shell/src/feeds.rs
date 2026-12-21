//! Ref-counted live topic feed scheduler pulling from [`gary_types::Platform`] only for active
//! subscribers, with per-topic cadence, local-time wall-aligned `clock`, and typed payload dedup.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gary_types::topic_payload::ClockSnapshot;
use gary_types::{CapabilityName, Instant, Platform, Topic, TopicPayload, WallTime};

struct FeedEntry {
    cadence: Duration,
    next_due: Instant,
    last_value: Option<TopicPayload>,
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

    /// Returns the active feed topics in deterministic order.
    pub(crate) fn active_keys(&self) -> impl Iterator<Item = &Topic> {
        self.active.keys()
    }

    /// Earliest instant at which any active topic feed is next due.
    #[must_use]
    pub fn next_deadline(&self) -> Option<Instant> {
        self.active.values().map(|e| e.next_due).min()
    }

    /// Forces immediate re-sampling of `topic`, returning a payload when its sampled value changed.
    pub fn refresh_now(
        &mut self,
        platform: &dyn Platform,
        topic: &Topic,
        now: Instant,
        wall: WallTime,
    ) -> Option<TopicPayload> {
        let entry = self.active.get_mut(topic)?;
        if matches!(topic, Topic::Capability(tc) if tc.get() == CapabilityName::Clock) {
            let subsec_us = wall.as_micros().rem_euclid(1_000_000) as u64;
            let rem_us = 1_000_000u64.saturating_sub(subsec_us).max(1_000);
            entry.next_due = now.saturating_add(Duration::from_micros(rem_us));
        } else {
            entry.next_due = now.saturating_add(entry.cadence);
        }
        sample_topic_if_changed(platform, topic, wall, &mut entry.last_value)
    }

    /// Returns the most recently sampled clock snapshot, if the clock feed has ticked.
    #[must_use]
    pub(crate) fn last_clock(&self) -> Option<&ClockSnapshot> {
        let tc = gary_types::TopicCapability::new(CapabilityName::Clock).ok()?;
        match self.active.get(&Topic::Capability(tc))?.last_value.as_ref() {
            Some(TopicPayload::Clock(snap)) => Some(snap),
            _ => None,
        }
    }

    /// Samples every active topic whose deadline is `<= now`, emitting only values that changed.
    pub fn sample_due(
        &mut self,
        platform: &dyn Platform,
        now: Instant,
        wall: WallTime,
    ) -> Vec<(Topic, TopicPayload)> {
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
            if let Some(changed) =
                sample_topic_if_changed(platform, topic, wall, &mut entry.last_value)
            {
                updates.push((topic.clone(), changed));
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
                CapabilityName::NowPlaying => Duration::from_millis(100),
                CapabilityName::Apps
                | CapabilityName::Clipboard
                | CapabilityName::Focus
                | CapabilityName::Session => Duration::from_millis(500),
                _ => Duration::from_secs(2),
            },
        }
    }
}

fn update_arc_variant<T: PartialEq>(
    slot: &mut Option<TopicPayload>,
    fresh: T,
    extract: fn(&TopicPayload) -> Option<&T>,
    wrap: fn(Arc<T>) -> TopicPayload,
) -> Option<TopicPayload> {
    if let Some(prev) = slot.as_ref().and_then(extract)
        && prev == &fresh
    {
        return None;
    }
    let payload = wrap(Arc::new(fresh));
    *slot = Some(payload.clone());
    Some(payload)
}

fn sample_topic_if_changed(
    platform: &dyn Platform,
    topic: &Topic,
    wall: WallTime,
    slot: &mut Option<TopicPayload>,
) -> Option<TopicPayload> {
    let Topic::Capability(tc) = topic else {
        return None;
    };
    match tc.get() {
        CapabilityName::Apps => update_arc_variant(
            slot,
            platform.apps_snapshot(),
            |p| match p {
                TopicPayload::Apps(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::Apps,
        ),
        CapabilityName::Audio => update_arc_variant(
            slot,
            platform.audio_snapshot(),
            |p| match p {
                TopicPayload::Audio(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::Audio,
        ),
        CapabilityName::Battery => update_arc_variant(
            slot,
            platform.battery_snapshot(),
            |p| match p {
                TopicPayload::Battery(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::Battery,
        ),
        CapabilityName::Bluetooth => update_arc_variant(
            slot,
            platform.bluetooth_snapshot(),
            |p| match p {
                TopicPayload::Bluetooth(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::Bluetooth,
        ),
        CapabilityName::Brightness => update_arc_variant(
            slot,
            platform.brightness_snapshot(),
            |p| match p {
                TopicPayload::Brightness(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::Brightness,
        ),
        CapabilityName::Clipboard => update_arc_variant(
            slot,
            platform.clipboard_snapshot(),
            |p| match p {
                TopicPayload::Clipboard(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::Clipboard,
        ),
        CapabilityName::Clock => {
            let payload = clock_snapshot_from_wall(wall, platform.local_utc_offset_secs(), slot)?;
            *slot = Some(payload.clone());
            Some(payload)
        }
        CapabilityName::Dock => update_arc_variant(
            slot,
            platform.dock_snapshot(),
            |p| match p {
                TopicPayload::Dock(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::Dock,
        ),
        CapabilityName::Focus => update_arc_variant(
            slot,
            platform.focus_snapshot(),
            |p| match p {
                TopicPayload::Focus(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::Focus,
        ),
        CapabilityName::NowPlaying => update_arc_variant(
            slot,
            platform.now_playing_snapshot(),
            |p| match p {
                TopicPayload::NowPlaying(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::NowPlaying,
        ),
        CapabilityName::Screen => update_arc_variant(
            slot,
            platform.snapshot_displays(),
            |p| match p {
                TopicPayload::Screen(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::Screen,
        ),
        CapabilityName::Session => update_arc_variant(
            slot,
            platform.session_snapshot(),
            |p| match p {
                TopicPayload::Session(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::Session,
        ),
        CapabilityName::System => update_arc_variant(
            slot,
            platform.system_snapshot(),
            |p| match p {
                TopicPayload::System(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::System,
        ),
        CapabilityName::WiFi => update_arc_variant(
            slot,
            platform.wifi_snapshot(),
            |p| match p {
                TopicPayload::Wifi(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::Wifi,
        ),
        CapabilityName::Calendar => update_arc_variant(
            slot,
            platform.calendar_snapshot(),
            |p| match p {
                TopicPayload::Calendar(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::Calendar,
        ),
        CapabilityName::Tray => update_arc_variant(
            slot,
            platform.tray_snapshot(),
            |p| match p {
                TopicPayload::Tray(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::Tray,
        ),
        CapabilityName::Notifications => {
            if matches!(slot.as_ref(), Some(TopicPayload::NotificationsEmpty)) {
                return None;
            }
            *slot = Some(TopicPayload::NotificationsEmpty);
            Some(TopicPayload::NotificationsEmpty)
        }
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
        | CapabilityName::Wallpaper => None,
    }
}

pub(crate) fn clock_snapshot_for_wall(wall: WallTime, utc_offset_secs: i32) -> ClockSnapshot {
    let utc_secs = wall.as_micros().div_euclid(1_000_000);
    let local_secs = utc_secs.saturating_add(i64::from(utc_offset_secs));
    let day_secs = local_secs.rem_euclid(86_400);
    let hour = day_secs / 3_600;
    let minute = (day_secs % 3_600) / 60;
    let second = day_secs % 60;
    let formatted_text: Arc<str> = Arc::from(format!("{hour:02}:{minute:02}"));
    ClockSnapshot {
        unix: utc_secs,
        hour,
        minute,
        second,
        text: Arc::clone(&formatted_text),
        formatted: formatted_text,
    }
}

fn clock_snapshot_from_wall(
    wall: WallTime,
    utc_offset_secs: i32,
    slot: &Option<TopicPayload>,
) -> Option<TopicPayload> {
    let utc_secs = wall.as_micros().div_euclid(1_000_000);
    let local_secs = utc_secs.saturating_add(i64::from(utc_offset_secs));
    let day_secs = local_secs.rem_euclid(86_400);
    let hour = day_secs / 3_600;
    let minute = (day_secs % 3_600) / 60;
    let second = day_secs % 60;
    if let Some(TopicPayload::Clock(prev)) = slot.as_ref()
        && prev.unix == utc_secs
        && prev.hour == hour
        && prev.minute == minute
        && prev.second == second
    {
        return None;
    }
    let (text, formatted) = match slot.as_ref() {
        Some(TopicPayload::Clock(prev)) if prev.hour == hour && prev.minute == minute => {
            (Arc::clone(&prev.text), Arc::clone(&prev.formatted))
        }
        _ => {
            let formatted_text: Arc<str> = Arc::from(format!("{hour:02}:{minute:02}"));
            (Arc::clone(&formatted_text), formatted_text)
        }
    };
    Some(TopicPayload::Clock(ClockSnapshot {
        unix: utc_secs,
        hour,
        minute,
        second,
        text,
        formatted,
    }))
}
