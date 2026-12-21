//! M7 `InputGates`: deterministic hardware media-key dispatch tables for enabled plugins.

use std::collections::{BTreeMap, BTreeSet};

use gary_config::PluginManifest;
use gary_types::{InvariantViolation, MediaKey, Modifiers, PluginId, ensure};

use crate::effect::Effect;

/// M7: Routes hardware media keys to enabled plugins.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InputGates {
    active: BTreeSet<PluginId>,
    media_targets: BTreeMap<MediaKey, Vec<PluginId>>,
    emitted_media_keys: BTreeSet<MediaKey>,
}

impl InputGates {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuilds deterministic dispatch tables for enabled plugins and emits delta claim effects.
    pub fn sync_catalog(
        &mut self,
        enabled: &BTreeSet<PluginId>,
        catalog: &BTreeMap<PluginId, PluginManifest>,
        effects: &mut Vec<Effect>,
    ) {
        let mut media_targets: BTreeMap<MediaKey, Vec<PluginId>> = BTreeMap::new();
        let mut active = BTreeSet::new();

        for (id, manifest) in catalog {
            if !enabled.contains(id) {
                continue;
            }
            active.insert(id.clone());
            for &media_key in &manifest.media_keys {
                let targets = media_targets.entry(media_key).or_default();
                if !targets.contains(id) {
                    targets.push(id.clone());
                }
            }
        }

        self.active = active;
        self.media_targets = media_targets;
        self.reconcile_media_keys(effects);
    }

    /// Removes every registration and releases all claimed media keys on shutdown.
    pub fn clear(&mut self, effects: &mut Vec<Effect>) {
        self.active.clear();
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
        for plugin in targets {
            effects.push(Effect::DispatchMediaKey {
                plugin: plugin.clone(),
                key,
                down,
                repeat,
                modifiers,
            });
        }
    }

    /// Returns the deterministic set of hardware media keys currently claimed.
    #[must_use]
    pub fn claimed_media_keys(&self) -> BTreeSet<MediaKey> {
        self.media_targets.keys().copied().collect()
    }

    /// Returns the ordered plugins subscribed to `key`.
    #[must_use]
    pub fn media_key_targets(&self, key: MediaKey) -> &[PluginId] {
        self.media_targets.get(&key).map_or(&[], Vec::as_slice)
    }

    /// Returns every plugin referenced by a media-key registration.
    #[must_use]
    pub fn target_plugins(&self) -> BTreeSet<PluginId> {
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
        let mut seen_targets: BTreeMap<MediaKey, BTreeSet<PluginId>> = BTreeMap::new();
        for (key, targets) in &self.media_targets {
            ensure(!targets.is_empty(), "InputGates", || {
                format!("empty target list for mediakey {key:?}")
            })?;
            let seen = seen_targets.entry(*key).or_default();
            for plugin in targets {
                ensure(self.active.contains(plugin), "InputGates", || {
                    format!("media key {key:?} targets inactive plugin {plugin}")
                })?;
                ensure(seen.insert(plugin.clone()), "InputGates", || {
                    format!("duplicate media key target {plugin} for {key:?}")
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
