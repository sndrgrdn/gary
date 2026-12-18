//! M5 `StateHub`: ref-counted topic feeds, deduplication, and global/scoped replay sessions.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gary_types::{InvariantViolation, PluginId, SlotKey, Topic, ensure};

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
    running_feeds: BTreeSet<Topic>,
    /// Latest live (non-replay) values per subscribed topic; never poisoned by replay data.
    live_latest: BTreeMap<Topic, Arc<serde_json::Value>>,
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
            running_feeds: BTreeSet::new(),
            live_latest: BTreeMap::new(),
            replay: ReplayState::Idle,
        }
    }

    /// Replaces `slot`'s subscription set, starting 0->1 feeds and stopping 1->0 feeds.
    pub fn set_subscriptions(&mut self, slot: &SlotKey, wanted: &BTreeSet<Topic>) -> Vec<Effect> {
        let mut effects = Vec::new();
        let current: BTreeSet<Topic> = self
            .subscribers
            .iter()
            .filter(|(_, set)| set.contains(slot))
            .map(|(t, _)| t.clone())
            .collect();

        for topic in current.difference(wanted) {
            self.unsubscribe_one(slot, topic, &mut effects);
        }
        for topic in wanted.difference(&current) {
            self.subscribe_one(slot, topic, &mut effects);
        }
        effects
    }

    /// Removes all subscriptions owned by `slot`.
    pub fn unsubscribe_all(&mut self, slot: &SlotKey) -> Vec<Effect> {
        self.set_subscriptions(slot, &BTreeSet::new())
    }

    /// Publishes a live topic update (deduplicated against `live_latest`, suppressed if globally replayed).
    pub fn publish_live(&mut self, topic: Topic, value: Arc<serde_json::Value>) -> Vec<Effect> {
        if let ReplayState::Global { topics } = &self.replay
            && topics.contains(&topic)
        {
            return Vec::new();
        }
        if !self.subscribers.contains_key(&topic) {
            return Vec::new();
        }
        if self
            .live_latest
            .get(&topic)
            .is_some_and(|prev| Arc::ptr_eq(prev, &value) || prev == &value)
        {
            return Vec::new();
        }
        self.live_latest.insert(topic.clone(), Arc::clone(&value));
        let mut effects = Vec::new();
        if let Some(subs) = self.subscribers.get(&topic) {
            for slot in subs {
                if let ReplayState::Scoped { plugin, topics } = &self.replay
                    && &slot.plugin == plugin
                    && topics.contains(&topic)
                {
                    continue;
                }
                effects.push(Effect::DeliverTopic {
                    slot: slot.clone(),
                    topic: topic.clone(),
                    value: Arc::clone(&value),
                });
            }
        }
        effects
    }

    /// Begins a global or plugin-scoped replay session.
    pub fn begin_replay(
        &mut self,
        topics: BTreeSet<Topic>,
        scoped_plugin: Option<PluginId>,
    ) -> Vec<Effect> {
        let mut effects = self.end_replay();
        if topics.is_empty() {
            return effects;
        }
        match scoped_plugin {
            None => {
                for topic in &topics {
                    if self.running_feeds.remove(topic) {
                        effects.push(Effect::StopTopicFeed(topic.clone()));
                    }
                }
                self.replay = ReplayState::Global { topics };
            }
            Some(plugin) => {
                self.replay = ReplayState::Scoped { plugin, topics };
            }
        }
        effects
    }

    /// Delivers a replay event inside the active replay session without poisoning `live_latest`.
    pub fn publish_replay(&mut self, topic: Topic, value: Arc<serde_json::Value>) -> Vec<Effect> {
        let mut effects = Vec::new();
        match &self.replay {
            ReplayState::Idle => {}
            ReplayState::Global { topics } => {
                if topics.contains(&topic)
                    && let Some(subs) = self.subscribers.get(&topic)
                {
                    for slot in subs {
                        effects.push(Effect::DeliverTopic {
                            slot: slot.clone(),
                            topic: topic.clone(),
                            value: value.clone(),
                        });
                    }
                }
            }
            ReplayState::Scoped { plugin, topics } => {
                if topics.contains(&topic)
                    && let Some(subs) = self.subscribers.get(&topic)
                {
                    for slot in subs {
                        if &slot.plugin == plugin {
                            effects.push(Effect::DeliverTopic {
                                slot: slot.clone(),
                                topic: topic.clone(),
                                value: value.clone(),
                            });
                        }
                    }
                }
            }
        }
        effects
    }

    /// Ends the active replay session, restarting suppressed live feeds or delivering the
    /// up-to-date `live_latest` values to scoped plugins.
    pub fn end_replay(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        let prev = std::mem::replace(&mut self.replay, ReplayState::Idle);
        match prev {
            ReplayState::Idle => {}
            ReplayState::Global { topics } => {
                for topic in topics {
                    if self.subscribers.contains_key(&topic)
                        && matches!(topic, Topic::Capability(_))
                        && self.running_feeds.insert(topic.clone())
                    {
                        effects.push(Effect::StartTopicFeed(topic.clone()));
                    }
                    if let Some(live) = self.live_latest.get(&topic)
                        && let Some(subs) = self.subscribers.get(&topic)
                    {
                        for slot in subs {
                            effects.push(Effect::DeliverTopic {
                                slot: slot.clone(),
                                topic: topic.clone(),
                                value: live.clone(),
                            });
                        }
                    }
                }
            }
            ReplayState::Scoped { plugin, topics } => {
                for topic in topics {
                    if let Some(live) = self.live_latest.get(&topic)
                        && let Some(subs) = self.subscribers.get(&topic)
                    {
                        for slot in subs {
                            if slot.plugin == plugin {
                                effects.push(Effect::DeliverTopic {
                                    slot: slot.clone(),
                                    topic: topic.clone(),
                                    value: live.clone(),
                                });
                            }
                        }
                    }
                }
            }
        }
        effects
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
            effects.push(Effect::DeliverTopic {
                slot: slot.clone(),
                topic: topic.clone(),
                value: val.clone(),
            });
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
        for (topic, subs) in &self.subscribers {
            ensure(!subs.is_empty(), "StateHub", || {
                format!("empty subscriber set retained for topic {topic}")
            })?;
            let globally_replayed =
                matches!(&self.replay, ReplayState::Global { topics } if topics.contains(topic));
            if matches!(topic, Topic::Capability(_)) && !globally_replayed {
                expected_feeds.insert(topic.clone());
            }
        }
        ensure(self.running_feeds == expected_feeds, "StateHub", || {
            format!(
                "running_feeds {:?} != expected {:?}",
                self.running_feeds, expected_feeds
            )
        })?;
        for topic in self.live_latest.keys() {
            ensure(self.subscribers.contains_key(topic), "StateHub", || {
                format!("cached latest value for unsubscribed topic {topic}")
            })?;
        }
        Ok(())
    }
}
