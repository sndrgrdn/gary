//! M7 `InputGates`: deterministic hotkey and media-key dispatch tables.

use std::collections::{BTreeMap, BTreeSet};

use gary_config::PluginManifest;
use gary_types::{Hotkey, InvariantViolation, MediaKey, PluginId, PluginKind, SlotKey, ensure};

use crate::effect::Effect;

/// M7: Routes global hotkeys and media keys to enabled, non-disabled plugin slots in `PluginKind::HANDLER_ORDER`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InputGates {
    hotkeys: BTreeMap<Hotkey, Vec<SlotKey>>,
    mediakeys: BTreeMap<MediaKey, Vec<SlotKey>>,
}

impl InputGates {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuilds deterministic dispatch tables from deduplicated catalog, excluding disabled slots.
    pub fn sync_catalog(
        &mut self,
        enabled: &BTreeSet<PluginId>,
        catalog: &BTreeMap<PluginId, PluginManifest>,
        disabled: &BTreeSet<SlotKey>,
    ) {
        self.hotkeys.clear();
        self.mediakeys.clear();

        for (id, manifest) in catalog {
            if !enabled.contains(id) {
                continue;
            }
            let Some(primary_kind) = PluginKind::HANDLER_ORDER.into_iter().find(|k| {
                manifest.kinds.contains(k)
                    && manifest.entry_points.contains_key(k)
                    && !disabled.contains(&SlotKey::new(id.clone(), *k))
            }) else {
                continue;
            };
            let target = SlotKey::new(id.clone(), primary_kind);
            for &hotkey in manifest.hotkeys.values() {
                let entry = self.hotkeys.entry(hotkey).or_default();
                if !entry.contains(&target) {
                    entry.push(target.clone());
                }
            }
            for &mk in &manifest.mediakeys {
                let entry = self.mediakeys.entry(mk).or_default();
                if !entry.contains(&target) {
                    entry.push(target.clone());
                }
            }
        }
    }

    #[must_use]
    pub fn on_hotkey(&self, hotkey: Hotkey) -> Vec<Effect> {
        let Some(targets) = self.hotkeys.get(&hotkey) else {
            return Vec::new();
        };
        targets
            .iter()
            .map(|slot| Effect::DispatchHotkey {
                slot: slot.clone(),
                hotkey,
            })
            .collect()
    }

    #[must_use]
    pub fn on_media_key(&self, key: MediaKey, down: bool) -> Vec<Effect> {
        let Some(targets) = self.mediakeys.get(&key) else {
            return Vec::new();
        };
        targets
            .iter()
            .map(|slot| Effect::DispatchMediaKey {
                slot: slot.clone(),
                key,
                down,
            })
            .collect()
    }

    #[must_use]
    pub fn hotkey_count(&self) -> usize {
        self.hotkeys.len()
    }

    #[must_use]
    pub fn mediakey_count(&self) -> usize {
        self.mediakeys.len()
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        for (hk, targets) in &self.hotkeys {
            ensure(!targets.is_empty(), "InputGates", || {
                format!("empty target list for hotkey {hk}")
            })?;
        }
        for (mk, targets) in &self.mediakeys {
            ensure(!targets.is_empty(), "InputGates", || {
                format!("empty target list for mediakey {mk}")
            })?;
        }
        Ok(())
    }
}
