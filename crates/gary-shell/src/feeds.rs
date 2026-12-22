//! Ref-counted live topic feed scheduler pulling from [`gary_types::Platform`] only for active
//! subscribers, with per-topic cadence, push-backed `0 Hz` skip mask, minute-aligned local-time
//! `clock`, `1 Hz` panel-open+playing `now-playing` elapsed tick, and typed payload dedup.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gary_types::topic_payload::ClockSnapshot;
use gary_types::{CapabilityName, Instant, Platform, Topic, TopicPayload, WallTime};

struct FeedEntry {
    cadence: Option<Duration>,
    next_due: Option<Instant>,
    last_value: Option<TopicPayload>,
}

/// Manages active live topic feeds driven by `Effect::StartTopicFeed` / `Effect::StopTopicFeed`.
#[derive(Default)]
pub struct TopicFeedScheduler {
    active: BTreeMap<Topic, FeedEntry>,
    push_bits: u32,
    np_panel_open: bool,
    np_is_playing: bool,
}

impl TopicFeedScheduler {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            active: BTreeMap::new(),
            push_bits: 0,
            np_panel_open: false,
            np_is_playing: false,
        }
    }

    /// Installs the platform's bitmask of push-backed capabilities (`0 Hz` polling).
    pub fn set_push_capabilities(&mut self, bits: u32) {
        self.push_bits = bits;
        let np_active = self.elapsed_tick_active(CapabilityName::NowPlaying);
        for (topic, entry) in &mut self.active {
            if let Topic::Capability(tc) = topic
                && (bits & tc.get().bit()) != 0
                && !(tc.get() == CapabilityName::NowPlaying && np_active)
            {
                entry.cadence = None;
                entry.next_due = None;
            }
        }
    }

    /// Enables or disables the `1 Hz` `NowPlaying` elapsed tick (strictly panel-open AND playing).
    pub fn set_now_playing_panel_open(&mut self, open: bool, now: Instant) {
        self.np_panel_open = open;
        self.reconcile_now_playing_cadence(now);
    }

    fn elapsed_tick_active(&self, cap: CapabilityName) -> bool {
        cap == CapabilityName::NowPlaying && self.np_panel_open && self.np_is_playing
    }

    fn reconcile_now_playing_cadence(&mut self, now: Instant) {
        let Some(tc) = gary_types::TopicCapability::try_new(CapabilityName::NowPlaying) else {
            return;
        };
        let topic = Topic::Capability(tc);
        let is_push = (self.push_bits & CapabilityName::NowPlaying.bit()) != 0;
        let active = self.np_panel_open && self.np_is_playing;
        if let Some(entry) = self.active.get_mut(&topic)
            && is_push
        {
            if active {
                entry.cadence = Some(Duration::from_secs(1));
                entry.next_due = Some(now.saturating_add(Duration::from_secs(1)));
            } else {
                entry.cadence = None;
                entry.next_due = None;
            }
        }
    }

    /// Starts polling `topic` immediately (`next_due = now`) at its tuned cadence, or registers
    /// push-only topics (`wm`, `weather`, and platform push-backed feeds) with `next_due = None`.
    pub fn start(&mut self, topic: Topic, now: Instant) {
        let is_push =
            matches!(&topic, Topic::Capability(tc) if (self.push_bits & tc.get().bit()) != 0);
        let cadence = if is_push {
            match &topic {
                Topic::Capability(tc) if self.elapsed_tick_active(tc.get()) => {
                    Some(Duration::from_secs(1))
                }
                _ => None,
            }
        } else {
            Self::cadence_for(&topic)
        };
        self.active.entry(topic).or_insert(FeedEntry {
            cadence,
            next_due: cadence.map(|_| now),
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
        self.active.values().filter_map(|e| e.next_due).min()
    }

    /// Forces immediate re-sampling of `topic`, returning a payload when its sampled value changed.
    pub fn refresh_now(
        &mut self,
        platform: &dyn Platform,
        topic: &Topic,
        now: Instant,
        wall: WallTime,
    ) -> Option<TopicPayload> {
        let changed = {
            let entry = self.active.get_mut(topic)?;
            if let Some(cadence) = entry.cadence {
                entry.next_due = Some(next_deadline_for(topic, cadence, now, wall));
            }
            sample_topic_if_changed(platform, topic, wall, &mut entry.last_value)
        };
        if let Some(TopicPayload::NowPlaying(ref snap)) = changed
            && self.np_is_playing != snap.is_playing
        {
            self.np_is_playing = snap.is_playing;
            self.reconcile_now_playing_cadence(now);
        }
        changed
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
        let mut playing_changed: Option<bool> = None;
        for (topic, entry) in &mut self.active {
            let (Some(cadence), Some(next_due)) = (entry.cadence, entry.next_due) else {
                continue;
            };
            if next_due > now {
                continue;
            }
            entry.next_due = Some(next_deadline_for(topic, cadence, now, wall));
            if let Some(changed) =
                sample_topic_if_changed(platform, topic, wall, &mut entry.last_value)
            {
                if let TopicPayload::NowPlaying(ref snap) = changed
                    && self.np_is_playing != snap.is_playing
                {
                    playing_changed = Some(snap.is_playing);
                }
                updates.push((topic.clone(), changed));
            }
        }
        if let Some(playing) = playing_changed {
            self.np_is_playing = playing;
            self.reconcile_now_playing_cadence(now);
        }
        updates
    }

    const fn cadence_for(topic: &Topic) -> Option<Duration> {
        match topic {
            Topic::Plugin(_) => Some(Duration::from_secs(2)),
            Topic::Capability(tc) => match tc.get() {
                CapabilityName::Agents
                | CapabilityName::Power
                | CapabilityName::Weather
                | CapabilityName::Wm
                | CapabilityName::MediaKeys => None,
                CapabilityName::Clock => Some(Duration::from_secs(60)),
                CapabilityName::Calendar => Some(Duration::from_secs(300)),
                CapabilityName::Audio | CapabilityName::Brightness => Some(Duration::from_secs(1)),
                CapabilityName::NowPlaying => Some(Duration::from_millis(100)),
                CapabilityName::Focus => Some(Duration::from_millis(500)),
                CapabilityName::Battery | CapabilityName::Bluetooth | CapabilityName::WiFi => {
                    Some(Duration::from_secs(2))
                }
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
        CapabilityName::Calendar => update_arc_variant(
            slot,
            platform.calendar_snapshot(),
            |p| match p {
                TopicPayload::Calendar(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::Calendar,
        ),
        CapabilityName::Clock => {
            let payload = clock_snapshot_from_wall(wall, platform.local_utc_offset_secs(), slot)?;
            *slot = Some(payload.clone());
            Some(payload)
        }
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
        CapabilityName::WiFi => update_arc_variant(
            slot,
            platform.wifi_snapshot(),
            |p| match p {
                TopicPayload::Wifi(v) => Some(v.as_ref()),
                _ => None,
            },
            TopicPayload::Wifi,
        ),
        CapabilityName::Agents
        | CapabilityName::MediaKeys
        | CapabilityName::Power
        | CapabilityName::Weather
        | CapabilityName::Wm => None,
    }
}

/// Computes the next deadline for `topic`, aligning `Clock` strictly to the next minute boundary
/// because Gary displays `HH:MM` without seconds.
pub(crate) fn next_deadline_for(
    topic: &Topic,
    cadence: Duration,
    now: Instant,
    wall: WallTime,
) -> Instant {
    if matches!(topic, Topic::Capability(tc) if tc.get() == CapabilityName::Clock) {
        let submin_us = wall.as_micros().rem_euclid(60_000_000) as u64;
        let rem_us = 60_000_000u64.saturating_sub(submin_us).max(1_000);
        now.saturating_add(Duration::from_micros(rem_us))
    } else {
        now.saturating_add(cadence)
    }
}

fn decompose_wall_clock(wall: WallTime, utc_offset_secs: i32) -> (i64, i64, i64, i64) {
    let utc_secs = wall.as_micros().div_euclid(1_000_000);
    let local_secs = utc_secs.saturating_add(i64::from(utc_offset_secs));
    let day_secs = local_secs.rem_euclid(86_400);
    (
        utc_secs,
        day_secs / 3_600,
        (day_secs % 3_600) / 60,
        day_secs % 60,
    )
}

pub(crate) fn clock_snapshot_for_wall(wall: WallTime, utc_offset_secs: i32) -> ClockSnapshot {
    let (utc_secs, hour, minute, second) = decompose_wall_clock(wall, utc_offset_secs);
    let formatted_text: Arc<str> = Arc::from(format!("{hour:02}:{minute:02}"));
    ClockSnapshot {
        unix: utc_secs,
        hour,
        minute,
        second,
        utc_offset_secs,
        text: Arc::clone(&formatted_text),
        formatted: formatted_text,
    }
}

fn clock_snapshot_from_wall(
    wall: WallTime,
    utc_offset_secs: i32,
    slot: &Option<TopicPayload>,
) -> Option<TopicPayload> {
    let (utc_secs, hour, minute, second) = decompose_wall_clock(wall, utc_offset_secs);
    if let Some(TopicPayload::Clock(prev)) = slot.as_ref()
        && prev.hour == hour
        && prev.minute == minute
        && prev.utc_offset_secs == utc_offset_secs
    {
        return None;
    }
    let formatted_text: Arc<str> = Arc::from(format!("{hour:02}:{minute:02}"));
    Some(TopicPayload::Clock(ClockSnapshot {
        unix: utc_secs,
        hour,
        minute,
        second,
        utc_offset_secs,
        text: Arc::clone(&formatted_text),
        formatted: formatted_text,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gary_types::platform::fake::FakePlatform;
    use gary_types::{NowPlayingSnapshot, TopicCapability};
    use tear_pbt::prelude::*;

    #[tear_pbt::test]
    fn clock_deadline_aligns_to_next_minute_boundary() {
        property(gens::u64_range(0..=59_999_999), |_cx, submin_us| {
            let tc = TopicCapability::try_new(CapabilityName::Clock);
            prop_assert!(tc.is_some());
            let Some(tc) = tc else { return };
            let topic = Topic::Capability(tc);
            let now = Instant::from_nanos(10_000_000_000);
            let wall = WallTime::from_micros(1_700_000_040_000_000i64 + submin_us as i64);
            let due = next_deadline_for(&topic, Duration::from_secs(60), now, wall);
            let delta_us = (due.as_nanos().saturating_sub(now.as_nanos())) / 1_000;
            let expected_us = 60_000_000u64.saturating_sub(submin_us).max(1_000);
            prop_assert_eq!(delta_us, expected_us);
        })
        .check();
    }

    #[tear_pbt::test]
    fn now_playing_elapsed_ticks_only_when_panel_open_and_playing() {
        property(
            gens::tuple((gens::bool(), gens::bool())),
            |_cx, (panel_open, is_playing)| {
                let platform = FakePlatform::new();
                platform.set_now_playing(NowPlayingSnapshot {
                    title: Some("Track".to_owned()),
                    is_playing,
                    duration: Some(120.0),
                    elapsed: Some(10.0),
                    ..NowPlayingSnapshot::default()
                });
                let Some(tc) = TopicCapability::try_new(CapabilityName::NowPlaying) else {
                    prop_assert!(false);
                    return;
                };
                let topic = Topic::Capability(tc);
                let mut sched = TopicFeedScheduler::new();
                sched.set_push_capabilities(CapabilityName::NowPlaying.bit());
                let t0 = Instant::from_nanos(1_000_000_000);
                sched.start(topic.clone(), t0);
                prop_assert!(sched.next_deadline().is_none());

                sched.set_now_playing_panel_open(panel_open, t0);
                let _ = sched.refresh_now(&platform, &topic, t0, WallTime::EPOCH);
                if panel_open && is_playing {
                    prop_assert_eq!(
                        sched.next_deadline(),
                        Some(t0.saturating_add(Duration::from_secs(1)))
                    );
                } else {
                    prop_assert!(sched.next_deadline().is_none());
                }
            },
        )
        .check();
    }
}
