//! Coalesced per-plugin `@gary/storage` explicit state machine with lazy loads, in-memory
//! [`Data`] snapshots, batched atomic flushes, and corrupt-file preservation.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard};

use gary_types::{InvariantViolation, PluginId, ensure};
use rune_psychoscript::Data;

use super::HostBridge;

const SUBJECT: &str = "PluginStorageEntry";
const MAX_STORAGE_KEYS: usize = 512;
const MAX_STORAGE_KEY_LEN: usize = 256;

type StorageMap = BTreeMap<String, Arc<Data>>;

/// Explicit per-plugin storage state machine.
///
/// Unloaded transitions to Clean (including from a missing file) or Corrupt when an existing
/// file cannot be read or parsed. Mutations move Clean/Dirty maps into Dirty;
/// [`HostBridge::flush_storage`] atomically persists Dirty entries and moves them back to Clean,
/// leaving `Dirty { last_error: Some(..) }` if the disk write fails. Corrupt is sticky and
/// surfaces its error on every operation without overwriting the file.
#[derive(Debug)]
pub enum PluginStorageEntry {
    /// Not yet loaded from disk.
    Unloaded,
    /// Loaded and identical to the persisted file (or no file exists yet).
    Clean(StorageMap),
    /// Modified in memory and waiting for [`HostBridge::flush_storage`].
    Dirty {
        values: StorageMap,
        last_error: Option<String>,
    },
    /// The file exists but could not be read or parsed; never overwritten implicitly.
    Corrupt { error: String },
}

fn corrupt(path: &Path, detail: impl std::fmt::Display) -> PluginStorageEntry {
    PluginStorageEntry::Corrupt {
        error: format!("storage file {} {detail}", path.display()),
    }
}

impl PluginStorageEntry {
    /// Checks state-machine invariants: bounded key count, valid key lengths, and non-empty
    /// error diagnostics.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        match self {
            Self::Unloaded => Ok(()),
            Self::Clean(values) => Self::check_values(values),
            Self::Dirty { values, last_error } => {
                Self::check_values(values)?;
                if let Some(error) = last_error {
                    ensure(!error.is_empty(), SUBJECT, || {
                        "empty Dirty last_error".to_owned()
                    })?;
                }
                Ok(())
            }
            Self::Corrupt { error } => ensure(!error.is_empty(), SUBJECT, || {
                "empty Corrupt error".to_owned()
            }),
        }
    }

    fn check_values(values: &StorageMap) -> Result<(), InvariantViolation> {
        ensure(values.len() <= MAX_STORAGE_KEYS, SUBJECT, || {
            format!("key count {} exceeds {MAX_STORAGE_KEYS}", values.len())
        })?;
        for key in values.keys() {
            ensure(
                !key.is_empty() && key.len() <= MAX_STORAGE_KEY_LEN,
                SUBJECT,
                || format!("invalid key length {}", key.len()),
            )?;
        }
        Ok(())
    }

    fn loaded(&self) -> Result<&StorageMap, String> {
        match self {
            Self::Clean(values) | Self::Dirty { values, .. } => Ok(values),
            Self::Corrupt { error } => Err(error.clone()),
            Self::Unloaded => Err("storage entry is unloaded".to_owned()),
        }
    }

    fn loaded_mut(&mut self) -> Result<&mut StorageMap, String> {
        match self {
            Self::Clean(values) | Self::Dirty { values, .. } => Ok(values),
            Self::Corrupt { error } => Err(error.clone()),
            Self::Unloaded => Err("storage entry is unloaded".to_owned()),
        }
    }

    fn mark_dirty(&mut self) {
        if let PluginStorageEntry::Clean(values) = self {
            let values = std::mem::take(values);
            *self = PluginStorageEntry::Dirty {
                values,
                last_error: None,
            };
        }
    }
}

fn mark_clean(entry: &mut PluginStorageEntry) {
    match std::mem::replace(entry, PluginStorageEntry::Unloaded) {
        PluginStorageEntry::Dirty { values, .. } => *entry = PluginStorageEntry::Clean(values),
        other => *entry = other,
    }
}

/// Storage state owned by one [`HostBridge`].
pub(super) struct StorageStore {
    root: Option<PathBuf>,
    entries: BTreeMap<PluginId, PluginStorageEntry>,
    dir_created: bool,
}

impl StorageStore {
    pub(super) fn new(root: Option<PathBuf>) -> Self {
        Self {
            root,
            entries: BTreeMap::new(),
            dir_created: false,
        }
    }

    fn file_path(&self, plugin: &PluginId) -> Option<PathBuf> {
        self.root
            .as_ref()
            .map(|dir| dir.join(format!("{}.json", plugin.as_str())))
    }

    fn load_entry(root: Option<&Path>, plugin: &PluginId) -> PluginStorageEntry {
        let Some(dir) = root else {
            return PluginStorageEntry::Clean(StorageMap::new());
        };
        let path = dir.join(format!("{}.json", plugin.as_str()));
        match fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&raw) {
                Ok(map) if map.len() > MAX_STORAGE_KEYS => {
                    corrupt(&path, format!("exceeds {MAX_STORAGE_KEYS} keys"))
                }
                Ok(map) => {
                    let mut values = StorageMap::new();
                    for (key, value) in map {
                        if key.is_empty() || key.len() > MAX_STORAGE_KEY_LEN {
                            return corrupt(
                                &path,
                                format!("contains invalid key length {}", key.len()),
                            );
                        }
                        values.insert(key, Arc::new(Data::from_json(&value)));
                    }
                    PluginStorageEntry::Clean(values)
                }
                Err(error) => corrupt(&path, format!("is corrupt: {error}")),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                PluginStorageEntry::Clean(StorageMap::new())
            }
            Err(error) => corrupt(&path, format!("read failed: {error}")),
        }
    }

    fn ensure_loaded(&mut self, plugin: &PluginId) -> &mut PluginStorageEntry {
        if !self.entries.contains_key(plugin) {
            let entry = Self::load_entry(self.root.as_deref(), plugin);
            self.entries.insert(plugin.clone(), entry);
        }
        self.entries
            .entry(plugin.clone())
            .or_insert(PluginStorageEntry::Unloaded)
    }

    fn ensure_dir(&mut self) -> Result<(), String> {
        if self.dir_created {
            return Ok(());
        }
        if let Some(root) = self.root.as_deref() {
            fs::create_dir_all(root).map_err(|error| format!("storage mkdir failed: {error}"))?;
        }
        self.dir_created = true;
        Ok(())
    }

    fn persist_values(path: &Path, values: &StorageMap) -> Result<(), String> {
        let json: BTreeMap<&str, serde_json::Value> = values
            .iter()
            .map(|(k, v)| (k.as_str(), v.to_json()))
            .collect();
        let text = serde_json::to_string(&json)
            .map_err(|error| format!("storage serialize failed: {error}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, text).map_err(|error| format!("storage write failed: {error}"))?;
        fs::rename(&tmp, path).map_err(|error| format!("storage rename failed: {error}"))
    }
}

fn insert_value(values: &mut StorageMap, key: &str, value: Arc<Data>) -> Result<(), String> {
    if let Some(slot) = values.get_mut(key) {
        *slot = value;
        return Ok(());
    }
    if values.len() >= MAX_STORAGE_KEYS {
        return Err(format!("storage key limit ({MAX_STORAGE_KEYS}) exceeded"));
    }
    values.insert(key.to_owned(), value);
    Ok(())
}

fn flush_entry(store: &mut StorageStore, plugin: &PluginId) -> Result<(), String> {
    let Some(path) = store.file_path(plugin) else {
        if let Some(entry) = store.entries.get_mut(plugin) {
            mark_clean(entry);
        }
        return Ok(());
    };
    if let Err(error) = store.ensure_dir() {
        record_error(&mut store.entries, plugin, &error);
        return Err(error);
    }
    let write = match store.entries.get(plugin) {
        Some(PluginStorageEntry::Dirty { values, .. }) => {
            StorageStore::persist_values(&path, values)
        }
        _ => Ok(()),
    };
    match write {
        Ok(()) => {
            if let Some(entry) = store.entries.get_mut(plugin) {
                mark_clean(entry);
            }
            Ok(())
        }
        Err(error) => {
            record_error(&mut store.entries, plugin, &error);
            Err(error)
        }
    }
}

fn record_error(
    entries: &mut BTreeMap<PluginId, PluginStorageEntry>,
    plugin: &PluginId,
    error: &str,
) {
    if let Some(PluginStorageEntry::Dirty { last_error, .. }) = entries.get_mut(plugin) {
        *last_error = Some(error.to_owned());
    }
}

impl HostBridge {
    fn lock_storage(&self) -> MutexGuard<'_, StorageStore> {
        self.storage
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(super) fn storage_get(
        &self,
        plugin: &PluginId,
        key: &str,
    ) -> Result<Option<Arc<Data>>, String> {
        let mut guard = self.lock_storage();
        Ok(guard.ensure_loaded(plugin).loaded()?.get(key).cloned())
    }

    pub(super) fn storage_get_all(&self, plugin: &PluginId) -> Result<StorageMap, String> {
        let mut guard = self.lock_storage();
        Ok(guard.ensure_loaded(plugin).loaded()?.clone())
    }

    pub(super) fn storage_keys(&self, plugin: &PluginId) -> Result<Vec<String>, String> {
        let mut guard = self.lock_storage();
        Ok(guard
            .ensure_loaded(plugin)
            .loaded()?
            .keys()
            .cloned()
            .collect())
    }

    pub(super) fn storage_set(
        &self,
        plugin: &PluginId,
        key: &str,
        value: Arc<Data>,
    ) -> Result<(), String> {
        if key.is_empty() || key.len() > MAX_STORAGE_KEY_LEN {
            return Err(format!(
                "storage key must be 1..={MAX_STORAGE_KEY_LEN} characters"
            ));
        }
        let mut guard = self.lock_storage();
        let entry = guard.ensure_loaded(plugin);
        let was_clean = matches!(entry, PluginStorageEntry::Clean(_));
        insert_value(entry.loaded_mut()?, key, value)?;
        if was_clean {
            entry.mark_dirty();
        }
        Ok(())
    }

    pub(super) fn storage_remove(&self, plugin: &PluginId, key: &str) -> Result<bool, String> {
        let mut guard = self.lock_storage();
        let entry = guard.ensure_loaded(plugin);
        let was_clean = matches!(entry, PluginStorageEntry::Clean(_));
        let removed = entry.loaded_mut()?.remove(key).is_some();
        if was_clean && removed {
            entry.mark_dirty();
        }
        Ok(removed)
    }

    pub(super) fn storage_clear(&self, plugin: &PluginId) -> Result<(), String> {
        let mut guard = self.lock_storage();
        let entry = guard.ensure_loaded(plugin);
        entry.loaded_mut()?.clear();
        entry.mark_dirty();
        Ok(())
    }

    /// Atomically flushes every dirty plugin's coalesced storage map as compact JSON via
    /// temp-file rename, transitioning each successful Dirty entry to Clean.
    ///
    /// Returns the number of entries flushed to Clean, or every failed `(plugin, error)`
    /// in deterministic plugin order. Failed entries remain Dirty with `last_error` set.
    pub fn flush_storage(&self) -> Result<usize, Vec<(PluginId, String)>> {
        let mut guard = self.lock_storage();
        let dirty: Vec<PluginId> = guard
            .entries
            .iter()
            .filter(|(_, entry)| matches!(entry, PluginStorageEntry::Dirty { .. }))
            .map(|(plugin, _)| plugin.clone())
            .collect();
        if dirty.is_empty() {
            return Ok(0);
        }
        let mut flushed = 0usize;
        let mut errors = Vec::new();
        for plugin in dirty {
            match flush_entry(&mut guard, &plugin) {
                Ok(()) => flushed += 1,
                Err(error) => errors.push((plugin, error)),
            }
        }
        if errors.is_empty() {
            Ok(flushed)
        } else {
            Err(errors)
        }
    }
}

impl Drop for HostBridge {
    fn drop(&mut self) {
        let _flushed = self.flush_storage();
    }
}
