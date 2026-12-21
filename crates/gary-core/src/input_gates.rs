//! M7 `InputGates`: deterministic hardware media-key dispatch tables for running slots.

use std::collections::{BTreeMap, BTreeSet};

use gary_config::PluginManifest;
use gary_types::{InvariantViolation, MediaKey, Modifiers, PluginId, PluginKind, SlotKey, ensure};

use crate::effect::Effect;

/// M7: Routes hardware media keys to running plugin slots in `PluginKind::HANDLER_ORDER`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InputGates {
    active_slots: BTreeSet<SlotKey>,
    media_targets: BTreeMap<MediaKey, Vec<SlotKey>>,
    emitted_media_keys: BTreeSet<MediaKey>,
}

impl InputGates {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuilds deterministic dispatch tables for running slots and emits delta claim effects.
    pub fn sync_catalog(
        &mut self,
        enabled: &BTreeSet<PluginId>,
        catalog: &BTreeMap<PluginId, PluginManifest>,
        running: &BTreeSet<SlotKey>,
        effects: &mut Vec<Effect>,
    ) {
        let mut media_targets: BTreeMap<MediaKey, Vec<SlotKey>> = BTreeMap::new();

        for (id, manifest) in catalog {
            if !enabled.contains(id) {
                continue;
            }
            let Some(primary_kind) = PluginKind::HANDLER_ORDER.into_iter().find(|kind| {
                manifest.kinds.contains(kind)
                    && manifest.entry_points.contains_key(kind)
                    && running.contains(&SlotKey::new(id.clone(), *kind))
            }) else {
                continue;
            };
            let target = SlotKey::new(id.clone(), primary_kind);
            for &media_key in &manifest.mediakeys {
                let targets = media_targets.entry(media_key).or_default();
                if !targets.contains(&target) {
                    targets.push(target.clone());
                }
            }
        }

        self.active_slots = running.clone();
        self.media_targets = media_targets;
        self.reconcile_media_keys(effects);
    }

    /// Removes every registration belonging to `slot`.
    pub fn remove_slot(&mut self, slot: &SlotKey, effects: &mut Vec<Effect>) {
        self.active_slots.remove(slot);
        for targets in self.media_targets.values_mut() {
            targets.retain(|owner| owner != slot);
        }
        self.media_targets.retain(|_, targets| !targets.is_empty());
        self.reconcile_media_keys(effects);
    }

    /// Removes every registration and releases all claimed media keys on shutdown.
    pub fn clear(&mut self, effects: &mut Vec<Effect>) {
        self.active_slots.clear();
        self.media_targets.clear();
        self.reconcile_media_keys(effects);
    }

    pub fn on_media_key(
        &self,
        key: MediaKey,
        down: bool,
        repeat: bool,
        modifiers: Modifiers,
        effects: &mut Vec<Effect>,
    ) {
        let Some(targets) = self.media_targets.get(&key) else {
            return;
        };
        for slot in targets {
            effects.push(Effect::DispatchMediaKey {
                slot: slot.clone(),
                key,
                down,
                repeat,
                modifiers,
            });
        }
    }

    /// Returns the deterministic set of hardware media keys currently claimed by running slots.
    #[must_use]
    pub fn claimed_media_keys(&self) -> BTreeSet<MediaKey> {
        self.media_targets.keys().copied().collect()
    }

    /// Returns the ordered running slots subscribed to `key`.
    #[must_use]
    pub fn media_key_targets(&self, key: MediaKey) -> &[SlotKey] {
        self.media_targets.get(&key).map_or(&[], Vec::as_slice)
    }

    /// Returns the current media-key claim set that has been emitted to the platform.
    #[must_use]
    pub fn emitted_media_keys(&self) -> &BTreeSet<MediaKey> {
        &self.emitted_media_keys
    }

    /// Returns every slot referenced by a media-key registration.
    #[must_use]
    pub fn target_slots(&self) -> BTreeSet<SlotKey> {
        self.media_targets
            .values()
            .flat_map(|targets| targets.iter().cloned())
            .collect()
    }

    fn reconcile_media_keys(&mut self, effects: &mut Vec<Effect>) {
        let wanted: BTreeSet<MediaKey> = self.media_targets.keys().copied().collect();
        if wanted != self.emitted_media_keys {
            self.emitted_media_keys = wanted.clone();
            effects.push(Effect::SyncMediaKeys { keys: wanted });
        }
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let mut seen_targets: BTreeMap<MediaKey, BTreeSet<SlotKey>> = BTreeMap::new();
        for (key, targets) in &self.media_targets {
            ensure(!targets.is_empty(), "InputGates", || {
                format!("empty target list for mediakey {key:?}")
            })?;
            let seen = seen_targets.entry(*key).or_default();
            for slot in targets {
                ensure(self.active_slots.contains(slot), "InputGates", || {
                    format!("media key {key:?} targets inactive slot {slot}")
                })?;
                ensure(seen.insert(slot.clone()), "InputGates", || {
                    format!("duplicate media key target {slot} for {key:?}")
                })?;
            }
        }
        let claimed: BTreeSet<MediaKey> = self.media_targets.keys().copied().collect();
        ensure(self.emitted_media_keys == claimed, "InputGates", || {
            "emitted media keys out of sync with claims".into()
        })?;
        Ok(())
    }
}
