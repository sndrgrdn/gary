//! M7 `InputGates`: deterministic hotkey and media-key dispatch tables for running slots.

use std::collections::{BTreeMap, BTreeSet};

use gary_config::PluginManifest;
use gary_types::{
    Hotkey, InvariantViolation, MediaKey, Modifiers, PluginId, PluginKind, SlotKey, ensure,
};

use crate::effect::Effect;

type HotkeyKey = (SlotKey, String);

/// M7: Routes global hotkeys and media keys to running plugin slots in `PluginKind::HANDLER_ORDER`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InputGates {
    active_slots: BTreeSet<SlotKey>,
    manifest_hotkeys: BTreeMap<HotkeyKey, Hotkey>,
    plugin_hotkeys: BTreeMap<HotkeyKey, Hotkey>,
    emitted_hotkeys: BTreeMap<HotkeyKey, Hotkey>,
    hotkeys: BTreeMap<Hotkey, Vec<HotkeyKey>>,
    media_targets: BTreeMap<MediaKey, Vec<SlotKey>>,
    emitted_media_keys: BTreeSet<MediaKey>,
}

impl InputGates {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuilds deterministic dispatch tables for running slots and emits delta registration effects.
    pub fn sync_catalog(
        &mut self,
        enabled: &BTreeSet<PluginId>,
        catalog: &BTreeMap<PluginId, PluginManifest>,
        running: &BTreeSet<SlotKey>,
        effects: &mut Vec<Effect>,
    ) {
        let mut manifest_hotkeys = BTreeMap::new();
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
            for (hotkey_id, &hotkey) in &manifest.hotkeys {
                manifest_hotkeys.insert((target.clone(), hotkey_id.clone()), hotkey);
            }
            for &media_key in &manifest.mediakeys {
                let targets = media_targets.entry(media_key).or_default();
                if !targets.contains(&target) {
                    targets.push(target.clone());
                }
            }
        }

        self.active_slots = running.clone();
        self.plugin_hotkeys
            .retain(|(slot, _), _| running.contains(slot));
        self.manifest_hotkeys = manifest_hotkeys;
        self.media_targets = media_targets;
        self.reconcile_hotkeys(effects);
        self.reconcile_media_keys(effects);
    }

    /// Registers a dynamic plugin hotkey for a running slot (newest registration for the key wins).
    pub fn register_plugin_hotkey(
        &mut self,
        slot: SlotKey,
        id: String,
        hotkey: Hotkey,
        effects: &mut Vec<Effect>,
    ) {
        if !self.active_slots.contains(&slot) {
            return;
        }
        self.plugin_hotkeys.insert((slot, id), hotkey);
        self.reconcile_hotkeys(effects);
    }

    /// Unregisters a dynamic plugin hotkey by slot and id.
    pub fn unregister_plugin_hotkey(
        &mut self,
        slot: &SlotKey,
        id: &str,
        effects: &mut Vec<Effect>,
    ) {
        if self
            .plugin_hotkeys
            .remove(&(slot.clone(), id.to_owned()))
            .is_some()
        {
            self.reconcile_hotkeys(effects);
        }
    }

    /// Removes every registration belonging to `slot`.
    pub fn remove_slot(&mut self, slot: &SlotKey, effects: &mut Vec<Effect>) {
        self.active_slots.remove(slot);
        self.plugin_hotkeys.retain(|(owner, _), _| owner != slot);
        self.manifest_hotkeys.retain(|(owner, _), _| owner != slot);
        for targets in self.media_targets.values_mut() {
            targets.retain(|owner| owner != slot);
        }
        self.media_targets.retain(|_, targets| !targets.is_empty());
        self.reconcile_hotkeys(effects);
        self.reconcile_media_keys(effects);
    }

    /// Removes every registration and releases all claimed media keys on shutdown.
    pub fn clear(&mut self, effects: &mut Vec<Effect>) {
        self.active_slots.clear();
        self.manifest_hotkeys.clear();
        self.plugin_hotkeys.clear();
        self.media_targets.clear();
        self.reconcile_hotkeys(effects);
        self.reconcile_media_keys(effects);
    }

    pub fn on_hotkey(&self, hotkey: Hotkey, effects: &mut Vec<Effect>) {
        let Some(targets) = self.hotkeys.get(&hotkey) else {
            return;
        };
        for (slot, id) in targets {
            effects.push(Effect::DispatchHotkey {
                slot: slot.clone(),
                id: id.clone(),
                hotkey,
            });
        }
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

    /// Returns the currently emitted `(slot, id) -> hotkey` registrations.
    #[must_use]
    pub fn emitted_hotkeys(&self) -> &BTreeMap<HotkeyKey, Hotkey> {
        &self.emitted_hotkeys
    }

    /// Returns the current media-key claim set that has been emitted to the platform.
    #[must_use]
    pub fn emitted_media_keys(&self) -> &BTreeSet<MediaKey> {
        &self.emitted_media_keys
    }

    /// Returns every slot referenced by a hotkey or media-key registration.
    #[must_use]
    pub fn target_slots(&self) -> BTreeSet<SlotKey> {
        self.emitted_hotkeys
            .keys()
            .map(|(slot, _)| slot.clone())
            .chain(
                self.media_targets
                    .values()
                    .flat_map(|targets| targets.iter().cloned()),
            )
            .collect()
    }

    fn reconcile_hotkeys(&mut self, effects: &mut Vec<Effect>) {
        let mut resolved = self.manifest_hotkeys.clone();
        for (key, hotkey) in &self.plugin_hotkeys {
            resolved.insert(key.clone(), *hotkey);
        }

        let removals: Vec<HotkeyKey> = self
            .emitted_hotkeys
            .keys()
            .filter(|key| !resolved.contains_key(*key))
            .cloned()
            .collect();
        for key in removals {
            self.emitted_hotkeys.remove(&key);
            effects.push(Effect::UnregisterHotkey {
                slot: key.0,
                id: key.1,
            });
        }

        let updates: Vec<(HotkeyKey, Hotkey)> = resolved
            .iter()
            .filter(|(key, hotkey)| self.emitted_hotkeys.get(*key) != Some(*hotkey))
            .map(|(key, hotkey)| (key.clone(), *hotkey))
            .collect();
        for (key, hotkey) in updates {
            self.emitted_hotkeys.insert(key.clone(), hotkey);
            effects.push(Effect::RegisterHotkey {
                slot: key.0,
                id: key.1,
                hotkey,
            });
        }

        let mut hotkeys: BTreeMap<Hotkey, Vec<HotkeyKey>> = BTreeMap::new();
        for (key, hotkey) in &self.emitted_hotkeys {
            hotkeys.entry(*hotkey).or_default().push(key.clone());
        }
        self.hotkeys = hotkeys;
    }

    fn reconcile_media_keys(&mut self, effects: &mut Vec<Effect>) {
        let wanted: BTreeSet<MediaKey> = self.media_targets.keys().copied().collect();
        if wanted != self.emitted_media_keys {
            self.emitted_media_keys = wanted.clone();
            effects.push(Effect::SyncMediaKeys { keys: wanted });
        }
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        for (slot, _) in self.manifest_hotkeys.keys() {
            ensure(self.active_slots.contains(slot), "InputGates", || {
                format!("manifest hotkey targets inactive slot {slot}")
            })?;
        }
        for (slot, _) in self.plugin_hotkeys.keys() {
            ensure(self.active_slots.contains(slot), "InputGates", || {
                format!("plugin hotkey targets inactive slot {slot}")
            })?;
        }
        let mut resolved = self.manifest_hotkeys.clone();
        for (key, hotkey) in &self.plugin_hotkeys {
            resolved.insert(key.clone(), *hotkey);
        }
        ensure(self.emitted_hotkeys == resolved, "InputGates", || {
            "emitted hotkeys out of sync with resolved registrations".into()
        })?;
        for (slot, _) in self.emitted_hotkeys.keys() {
            ensure(self.active_slots.contains(slot), "InputGates", || {
                format!("emitted hotkey targets inactive slot {slot}")
            })?;
        }
        let mut expected_hotkeys: BTreeMap<Hotkey, Vec<HotkeyKey>> = BTreeMap::new();
        for (key, hotkey) in &self.emitted_hotkeys {
            expected_hotkeys
                .entry(*hotkey)
                .or_default()
                .push(key.clone());
        }
        ensure(self.hotkeys == expected_hotkeys, "InputGates", || {
            "hotkey dispatch index out of sync with registrations".into()
        })?;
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
