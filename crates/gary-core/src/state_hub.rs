//! M5 `StateHub`: ref-counted topic feeds, deduplication, and global/scoped replay sessions.

use std::collections::{BTreeMap, BTreeSet};

use gary_types::{InvariantViolation, PluginId, SlotKey, Topic, TopicPayload, ensure};

use crate::effect::Effect;

/// Active replay mode for [`StateHub`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayState {
    Idle,
    Global {
        topics: BTreeSet<Topic>,
    },
    Scoped {
        plugin: PluginId,
        topics: BTreeSet<Topic>,
    },
}

/// Deterministic pub-sub topic hub with ref-counted capability feeds.
#[derive(Debug, Clone, PartialEq)]
pub struct StateHub {
    subscribers: BTreeMap<Topic, BTreeSet<SlotKey>>,
    slot_topics: BTreeMap<SlotKey, BTreeSet<Topic>>,
    running_feeds: BTreeSet<Topic>,
    /// Latest live (non-replay) values per subscribed topic; never poisoned by replay data.
    live_latest: BTreeMap<Topic, TopicPayload>,
    replay: ReplayState,
}

impl Default for StateHub {
    fn default() -> Self {
        Self::new()
    }
}

impl StateHub {
    #[must_use]
    pub fn new() -> Self {
        Self {
            subscribers: BTreeMap::new(),
            slot_topics: BTreeMap::new(),
            running_feeds: BTreeSet::new(),
            live_latest: BTreeMap::new(),
            replay: ReplayState::Idle,
        }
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

    /// Publishes a live topic update (deduplicated against `live_latest`, suppressed if globally replayed).
    pub fn publish_live(&mut self, topic: Topic, value: TopicPayload, effects: &mut Vec<Effect>) {
        if let ReplayState::Global { topics } = &self.replay
            && topics.contains(&topic)
        {
            return;
        }
        if !self.subscribers.contains_key(&topic) {
            return;
        }
        if self.live_latest.get(&topic) == Some(&value) {
            return;
        }
        self.live_latest.insert(topic.clone(), value.clone());
        let scoped = match &self.replay {
            ReplayState::Scoped { plugin, topics } => Some((plugin, topics)),
            ReplayState::Idle | ReplayState::Global { .. } => None,
        };
        if let Some(subs) = self.subscribers.get(&topic) {
            effects.reserve(subs.len());
            for slot in subs {
                if let Some((plugin, topics)) = scoped
                    && &slot.plugin == plugin
                    && topics.contains(&topic)
                {
                    continue;
                }
                push_deliver(slot, &topic, &value, effects);
            }
        }
    }

    /// Begins a global or plugin-scoped replay session, netting feed transitions and deliveries.
    pub fn begin_replay(
        &mut self,
        topics: BTreeSet<Topic>,
        scoped_plugin: Option<PluginId>,
        effects: &mut Vec<Effect>,
    ) {
        let next = if topics.is_empty() {
            ReplayState::Idle
        } else {
            match scoped_plugin {
                None => ReplayState::Global { topics },
                Some(plugin) => ReplayState::Scoped { plugin, topics },
            }
        };
        self.transition_replay(next, effects);
    }

    /// Delivers a replay event inside the active replay session without poisoning `live_latest`.
    pub fn publish_replay(&mut self, topic: Topic, value: TopicPayload, effects: &mut Vec<Effect>) {
        match &self.replay {
            ReplayState::Idle => {}
            ReplayState::Global { topics } => {
                if topics.contains(&topic)
                    && let Some(subs) = self.subscribers.get(&topic)
                {
                    for slot in subs {
                        push_deliver(slot, &topic, &value, effects);
                    }
                }
            }
            ReplayState::Scoped { plugin, topics } => {
                if topics.contains(&topic)
                    && let Some(subs) = self.subscribers.get(&topic)
                {
                    for slot in subs {
                        if &slot.plugin == plugin {
                            push_deliver(slot, &topic, &value, effects);
                        }
                    }
                }
            }
        }
    }

    /// Ends the active replay session, restarting suppressed live feeds or delivering latest live values.
    pub fn end_replay(&mut self, effects: &mut Vec<Effect>) {
        self.transition_replay(ReplayState::Idle, effects);
    }

    fn transition_replay(&mut self, next: ReplayState, effects: &mut Vec<Effect>) {
        let previous = std::mem::replace(&mut self.replay, ReplayState::Idle);
        self.transition_feeds(&previous, &next, effects);
        self.deliver_after_replay(&previous, &next, effects);
        self.replay = next;
    }

    fn transition_feeds(
        &mut self,
        previous: &ReplayState,
        next: &ReplayState,
        effects: &mut Vec<Effect>,
    ) {
        let previous_global = match previous {
            ReplayState::Global { topics } => Some(topics),
            ReplayState::Idle | ReplayState::Scoped { .. } => None,
        };
        let next_global = match next {
            ReplayState::Global { topics } => Some(topics),
            ReplayState::Idle | ReplayState::Scoped { .. } => None,
        };
        if let Some(next_topics) = next_global {
            for topic in next_topics {
                let was_suppressed = previous_global.is_some_and(|topics| topics.contains(topic));
                if !was_suppressed && self.running_feeds.remove(topic) {
                    effects.push(Effect::StopTopicFeed(topic.clone()));
                }
            }
        }
        if let Some(previous_topics) = previous_global {
            for topic in previous_topics {
                let still_suppressed = next_global.is_some_and(|topics| topics.contains(topic));
                if !still_suppressed
                    && matches!(topic, Topic::Capability(_))
                    && self.subscribers.contains_key(topic)
                    && self.running_feeds.insert(topic.clone())
                {
                    effects.push(Effect::StartTopicFeed(topic.clone()));
                }
            }
        }
    }

    fn deliver_after_replay(
        &self,
        previous: &ReplayState,
        next: &ReplayState,
        effects: &mut Vec<Effect>,
    ) {
        match previous {
            ReplayState::Idle => {}
            ReplayState::Global { topics } => {
                for topic in topics {
                    let Some(subs) = self.subscribers.get(topic) else {
                        continue;
                    };
                    let Some(value) = self.live_latest.get(topic) else {
                        continue;
                    };
                    for slot in subs {
                        if !slot_suppressed(slot, topic, next) {
                            push_deliver(slot, topic, value, effects);
                        }
                    }
                }
            }
            ReplayState::Scoped { plugin, topics } => {
                for topic in topics {
                    let Some(subs) = self.subscribers.get(topic) else {
                        continue;
                    };
                    let Some(value) = self.live_latest.get(topic) else {
                        continue;
                    };
                    for slot in subs {
                        if &slot.plugin == plugin && !slot_suppressed(slot, topic, next) {
                            push_deliver(slot, topic, value, effects);
                        }
                    }
                }
            }
        }
    }

    fn subscribe_one(&mut self, slot: &SlotKey, topic: &Topic, effects: &mut Vec<Effect>) {
        let entry = self.subscribers.entry(topic.clone()).or_default();
        let was_empty = entry.is_empty();
        entry.insert(slot.clone());
        let global_suppressed =
            matches!(&self.replay, ReplayState::Global { topics } if topics.contains(topic));
        let scoped_suppressed = matches!(
            &self.replay,
            ReplayState::Scoped { plugin, topics } if &slot.plugin == plugin && topics.contains(topic)
        );
        if was_empty
            && matches!(topic, Topic::Capability(_))
            && !global_suppressed
            && self.running_feeds.insert(topic.clone())
        {
            effects.push(Effect::StartTopicFeed(topic.clone()));
        }
        if !global_suppressed
            && !scoped_suppressed
            && let Some(val) = self.live_latest.get(topic)
        {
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

    #[must_use]
    pub fn replay_state(&self) -> &ReplayState {
        &self.replay
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        match &self.replay {
            ReplayState::Idle => {}
            ReplayState::Global { topics } | ReplayState::Scoped { topics, .. } => {
                ensure(!topics.is_empty(), "StateHub", || {
                    "active replay state has empty topics".into()
                })?;
            }
        }
        let mut expected_feeds = BTreeSet::new();
        let mut expected_index: BTreeMap<SlotKey, BTreeSet<Topic>> = BTreeMap::new();
        for (topic, subs) in &self.subscribers {
            ensure(!subs.is_empty(), "StateHub", || {
                format!("empty subscriber set retained for topic {topic}")
            })?;
            let globally_replayed =
                matches!(&self.replay, ReplayState::Global { topics } if topics.contains(topic));
            if matches!(topic, Topic::Capability(_)) && !globally_replayed {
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

fn slot_suppressed(slot: &SlotKey, topic: &Topic, replay: &ReplayState) -> bool {
    match replay {
        ReplayState::Idle => false,
        ReplayState::Global { topics } => topics.contains(topic),
        ReplayState::Scoped { plugin, topics } => &slot.plugin == plugin && topics.contains(topic),
    }
}
