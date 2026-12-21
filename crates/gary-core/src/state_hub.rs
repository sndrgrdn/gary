//! M5 `StateHub`: ref-counted topic feeds and deduplicated live delivery.

use std::collections::{BTreeMap, BTreeSet};

use gary_types::{InvariantViolation, SlotKey, Topic, TopicPayload, ensure};

use crate::effect::Effect;

/// Deterministic pub-sub topic hub with ref-counted capability feeds.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StateHub {
    subscribers: BTreeMap<Topic, BTreeSet<SlotKey>>,
    slot_topics: BTreeMap<SlotKey, BTreeSet<Topic>>,
    running_feeds: BTreeSet<Topic>,
    live_latest: BTreeMap<Topic, TopicPayload>,
}

impl StateHub {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces `slot`'s subscription set, starting 0->1 feeds and stopping 1->0 feeds.
    pub fn set_subscriptions(
        &mut self,
        slot: &SlotKey,
        wanted: &BTreeSet<Topic>,
        effects: &mut Vec<Effect>,
    ) {
        let current = self.slot_topics.remove(slot).unwrap_or_default();
        for topic in current.difference(wanted) {
            self.unsubscribe_one(slot, topic, effects);
        }
        for topic in wanted.difference(&current) {
            self.subscribe_one(slot, topic, effects);
        }
        if !wanted.is_empty() {
            self.slot_topics.insert(slot.clone(), wanted.clone());
        }
    }

    /// Removes all subscriptions owned by `slot`.
    pub fn unsubscribe_all(&mut self, slot: &SlotKey, effects: &mut Vec<Effect>) {
        if let Some(current) = self.slot_topics.remove(slot) {
            for topic in &current {
                self.unsubscribe_one(slot, topic, effects);
            }
        }
    }

    /// Publishes a live topic update (deduplicated against `live_latest`).
    pub fn publish_live(&mut self, topic: Topic, value: TopicPayload, effects: &mut Vec<Effect>) {
        if !self.subscribers.contains_key(&topic) {
            return;
        }
        if self.live_latest.get(&topic) == Some(&value) {
            return;
        }
        self.live_latest.insert(topic.clone(), value.clone());
        if let Some(subs) = self.subscribers.get(&topic) {
            effects.reserve(subs.len());
            for slot in subs {
                push_deliver(slot, &topic, &value, effects);
            }
        }
    }

    fn subscribe_one(&mut self, slot: &SlotKey, topic: &Topic, effects: &mut Vec<Effect>) {
        let entry = self.subscribers.entry(topic.clone()).or_default();
        let was_empty = entry.is_empty();
        entry.insert(slot.clone());
        if was_empty
            && matches!(topic, Topic::Capability(_))
            && self.running_feeds.insert(topic.clone())
        {
            effects.push(Effect::StartTopicFeed(topic.clone()));
        }
        if let Some(val) = self.live_latest.get(topic) {
            push_deliver(slot, topic, val, effects);
        }
    }

    fn unsubscribe_one(&mut self, slot: &SlotKey, topic: &Topic, effects: &mut Vec<Effect>) {
        let empty = if let Some(set) = self.subscribers.get_mut(topic) {
            set.remove(slot);
            set.is_empty()
        } else {
            false
        };
        if empty {
            self.subscribers.remove(topic);
            self.live_latest.remove(topic);
            if self.running_feeds.remove(topic) {
                effects.push(Effect::StopTopicFeed(topic.clone()));
            }
        }
    }

    #[must_use]
    pub fn running_feeds(&self) -> &BTreeSet<Topic> {
        &self.running_feeds
    }

    #[must_use]
    pub fn subscribers(&self) -> &BTreeMap<Topic, BTreeSet<SlotKey>> {
        &self.subscribers
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let mut expected_feeds = BTreeSet::new();
        let mut expected_index: BTreeMap<SlotKey, BTreeSet<Topic>> = BTreeMap::new();
        for (topic, subs) in &self.subscribers {
            ensure(!subs.is_empty(), "StateHub", || {
                format!("empty subscriber set retained for topic {topic}")
            })?;
            if matches!(topic, Topic::Capability(_)) {
                expected_feeds.insert(topic.clone());
            }
            for slot in subs {
                expected_index
                    .entry(slot.clone())
                    .or_default()
                    .insert(topic.clone());
            }
        }
        ensure(self.running_feeds == expected_feeds, "StateHub", || {
            format!(
                "running_feeds {:?} != expected {:?}",
                self.running_feeds, expected_feeds
            )
        })?;
        ensure(self.slot_topics == expected_index, "StateHub", || {
            "slot topic index out of sync with subscribers".into()
        })?;
        for topic in self.live_latest.keys() {
            ensure(self.subscribers.contains_key(topic), "StateHub", || {
                format!("cached latest value for unsubscribed topic {topic}")
            })?;
        }
        Ok(())
    }
}

fn push_deliver(slot: &SlotKey, topic: &Topic, value: &TopicPayload, effects: &mut Vec<Effect>) {
    effects.push(Effect::DeliverTopic {
        slot: slot.clone(),
        topic: topic.clone(),
        value: value.clone(),
    });
}
