//! Standard `@gary/*` host modules (`@gary/theme`, `@gary/config`, `@gary/state`, `@gary/log`,
//! `@gary/storage`) and extensible capability module registration.
//!
//! Hot-path snapshots (`theme`, `plugin_settings`, `latest_topics`) store pre-converted
//! `Arc<rune_psychoscript::Data>` values so plugin reads perform zero JSON re-parsing, and logs
//! live in a separate bounded ring buffer so log writes never block hot-path reads.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use gary_config::Theme;
use gary_types::{CapabilityName, PluginId, SlotKey, Topic};
use rune_psychoscript::{Data, Host, JsResult, Val};

const MAX_LOG_RECORDS: usize = 512;
const MAX_STORAGE_KEYS: usize = 512;

/// One structured log line emitted by a plugin via `@gary/log`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRecord {
    pub slot: SlotKey,
    pub level: &'static str,
    pub message: String,
}

/// Pre-converted read-heavy snapshots shared synchronously with plugin VMs.
#[derive(Debug)]
pub struct HostBridgeData {
    pub theme_data: Arc<Data>,
    pub plugin_settings: BTreeMap<String, Arc<Data>>,
    pub latest_topics: BTreeMap<Topic, Arc<Data>>,
}

#[derive(Debug, Default)]
struct PluginStorageState {
    root: Option<PathBuf>,
    loaded: BTreeMap<PluginId, BTreeMap<String, serde_json::Value>>,
}

impl PluginStorageState {
    fn file_path(&self, plugin: &PluginId) -> Option<PathBuf> {
        self.root
            .as_ref()
            .map(|dir| dir.join(format!("{}.json", plugin.as_str())))
    }

    fn ensure_loaded(&mut self, plugin: &PluginId) -> &mut BTreeMap<String, serde_json::Value> {
        if !self.loaded.contains_key(plugin) {
            let initial = self
                .file_path(plugin)
                .and_then(|path| fs::read_to_string(path).ok())
                .and_then(|raw| {
                    serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&raw).ok()
                })
                .unwrap_or_default();
            self.loaded.insert(plugin.clone(), initial);
        }
        self.loaded.entry(plugin.clone()).or_default()
    }

    fn persist(&self, plugin: &PluginId) -> Result<(), String> {
        let Some(path) = self.file_path(plugin) else {
            return Ok(());
        };
        let Some(map) = self.loaded.get(plugin) else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("storage mkdir failed: {e}"))?;
        }
        let json = serde_json::to_string_pretty(map)
            .map_err(|e| format!("storage serialize failed: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, format!("{json}\n")).map_err(|e| format!("storage write failed: {e}"))?;
        fs::rename(&tmp, &path).map_err(|e| format!("storage rename failed: {e}"))
    }
}

/// Shared host bridge splitting read-heavy data snapshots from logs and per-plugin storage.
#[derive(Debug)]
pub struct HostBridge {
    pub data: RwLock<HostBridgeData>,
    pub logs: Mutex<VecDeque<LogRecord>>,
    storage: Mutex<PluginStorageState>,
}

impl HostBridge {
    /// Creates an in-memory shared bridge initialized from a resolved [`Theme`] and settings.
    #[must_use]
    pub fn new(theme: &Theme, settings: BTreeMap<String, serde_json::Value>) -> Arc<Self> {
        Self::new_with_storage(theme, settings, None)
    }

    /// Creates a shared bridge with optional disk-backed per-plugin JSON storage under `storage_root`.
    #[must_use]
    pub fn new_with_storage(
        theme: &Theme,
        settings: BTreeMap<String, serde_json::Value>,
        storage_root: Option<PathBuf>,
    ) -> Arc<Self> {
        let theme_val = serde_json::to_value(theme).unwrap_or(serde_json::Value::Null);
        let plugin_settings = settings
            .into_iter()
            .map(|(k, v)| (k, Arc::new(Data::from_json(&v))))
            .collect();
        Arc::new(Self {
            data: RwLock::new(HostBridgeData {
                theme_data: Arc::new(Data::from_json(&theme_val)),
                plugin_settings,
                latest_topics: BTreeMap::new(),
            }),
            logs: Mutex::new(VecDeque::with_capacity(64)),
            storage: Mutex::new(PluginStorageState {
                root: storage_root,
                loaded: BTreeMap::new(),
            }),
        })
    }

    /// Returns the disk storage root directory, if configured.
    #[must_use]
    pub fn storage_root(&self) -> Option<PathBuf> {
        self.storage.lock().ok().and_then(|s| s.root.clone())
    }

    /// Replaces the live theme snapshot seen by `@gary/theme.get()`.
    pub fn set_theme(&self, theme: &Theme) {
        let val = serde_json::to_value(theme).unwrap_or(serde_json::Value::Null);
        let data = Arc::new(Data::from_json(&val));
        if let Ok(mut guard) = self.data.write() {
            guard.theme_data = data;
        }
    }

    /// Updates a topic's latest cached [`Data`] once per publication.
    pub fn set_latest_topic(&self, topic: Topic, data: Arc<Data>) {
        if let Ok(mut guard) = self.data.write() {
            guard.latest_topics.insert(topic, data);
        }
    }

    /// Appends a log line into the bounded log ring without touching the read lock.
    pub fn push_log(&self, record: LogRecord) {
        if let Ok(mut guard) = self.logs.lock() {
            if guard.len() == MAX_LOG_RECORDS {
                guard.pop_front();
            }
            guard.push_back(record);
        }
    }

    /// Returns a snapshot of buffered log records.
    #[must_use]
    pub fn snapshot_logs(&self) -> Vec<LogRecord> {
        self.logs
            .lock()
            .map(|g| g.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn storage_get(&self, plugin: &PluginId, key: &str) -> Option<serde_json::Value> {
        let mut guard = self.storage.lock().ok()?;
        guard.ensure_loaded(plugin).get(key).cloned()
    }

    fn storage_get_all(&self, plugin: &PluginId) -> BTreeMap<String, serde_json::Value> {
        let Ok(mut guard) = self.storage.lock() else {
            return BTreeMap::new();
        };
        guard.ensure_loaded(plugin).clone()
    }

    fn storage_keys(&self, plugin: &PluginId) -> Vec<String> {
        let Ok(mut guard) = self.storage.lock() else {
            return Vec::new();
        };
        guard.ensure_loaded(plugin).keys().cloned().collect()
    }

    fn storage_set(
        &self,
        plugin: &PluginId,
        key: String,
        value: serde_json::Value,
    ) -> Result<(), String> {
        let mut guard = self
            .storage
            .lock()
            .map_err(|_| "storage lock poisoned".to_owned())?;
        let map = guard.ensure_loaded(plugin);
        if !map.contains_key(&key) && map.len() >= MAX_STORAGE_KEYS {
            return Err(format!("storage key limit ({MAX_STORAGE_KEYS}) exceeded"));
        }
        map.insert(key, value);
        guard.persist(plugin)
    }

    fn storage_remove(&self, plugin: &PluginId, key: &str) -> Result<bool, String> {
        let mut guard = self
            .storage
            .lock()
            .map_err(|_| "storage lock poisoned".to_owned())?;
        let removed = guard.ensure_loaded(plugin).remove(key).is_some();
        if removed {
            guard.persist(plugin)?;
        }
        Ok(removed)
    }

    fn storage_clear(&self, plugin: &PluginId) -> Result<(), String> {
        let mut guard = self
            .storage
            .lock()
            .map_err(|_| "storage lock poisoned".to_owned())?;
        guard.ensure_loaded(plugin).clear();
        guard.persist(plugin)
    }
}

/// Ensures `path` is a readable directory path (helper for storage tests).
#[must_use]
pub fn storage_file_for(root: &Path, plugin: &PluginId) -> PathBuf {
    root.join(format!("{}.json", plugin.as_str()))
}

/// Thread-safe handle shared between the host shell and plugin VMs.
pub type SharedHostBridge = Arc<HostBridge>;

/// Extension hook allowing `gary-caps` to bind capability-gated `@gary/<cap>` host modules into a VM.
pub trait CapabilityBinder: Send + Sync + 'static {
    fn bind_capability(
        &self,
        cap: CapabilityName,
        slot: &SlotKey,
        host: &mut Host<'_>,
    ) -> JsResult<()>;
}

/// Bundles core host state + optional capability binder for one plugin VM slot.
#[derive(Clone)]
pub struct HostBinder {
    pub slot: SlotKey,
    pub allowed_uses: BTreeSet<CapabilityName>,
    pub subscribed_topics: BTreeSet<Topic>,
    pub bridge: SharedHostBridge,
    pub capabilities: Option<Arc<dyn CapabilityBinder>>,
}

impl HostBinder {
    /// Convenience constructor forwarding to [`HostBridge::new`].
    #[must_use]
    pub fn new_bridge(
        theme: &Theme,
        settings: BTreeMap<String, serde_json::Value>,
    ) -> SharedHostBridge {
        HostBridge::new(theme, settings)
    }

    /// Registers `@gary/theme`, `@gary/config`, `@gary/state`, `@gary/log`, `@gary/storage`,
    /// and every allowed `@gary/<cap>` module inside a freshly booted VM.
    pub fn install(&self, host: &mut Host<'_>) -> JsResult<()> {
        self.register_theme_module(host)?;
        self.register_config_module(host)?;
        self.register_state_module(host)?;
        self.register_log_module(host)?;
        self.register_storage_module(host)?;

        if let Some(ref binder) = self.capabilities {
            for &cap in &self.allowed_uses {
                binder.bind_capability(cap, &self.slot, host)?;
            }
        }
        Ok(())
    }

    fn register_theme_module(&self, host: &mut Host<'_>) -> JsResult<()> {
        let bridge = Arc::clone(&self.bridge);
        let obj = host.ctx().new_object(1);
        let get_fn = host.ctx().new_local_fn("get", move |ctx, _args| {
            let data = bridge
                .data
                .read()
                .map(|s| Arc::clone(&s.theme_data))
                .unwrap_or_else(|_| Arc::new(Data::from_json(&serde_json::Value::Null)));
            Ok(data.to_val(ctx))
        });
        host.ctx().obj_set_str(obj, "get", get_fn);
        host.register_module("@gary/theme", obj);
        Ok(())
    }

    fn register_config_module(&self, host: &mut Host<'_>) -> JsResult<()> {
        let bridge = Arc::clone(&self.bridge);
        let obj = host.ctx().new_object(2);
        let get_all = host.ctx().new_local_fn("getAll", move |ctx, _args| {
            let out = ctx.new_object(4);
            if let Ok(guard) = bridge.data.read() {
                for (k, v) in &guard.plugin_settings {
                    let jv = v.to_val(ctx);
                    ctx.obj_set_str(out, k, jv);
                }
            }
            Ok(out)
        });
        let bridge2 = Arc::clone(&self.bridge);
        let get_one = host.ctx().new_local_fn("get", move |ctx, args| {
            let Some(name) = ctx.as_str(args.get(0)) else {
                return Ok(Val::UNDEFINED);
            };
            let found = bridge2
                .data
                .read()
                .ok()
                .and_then(|s| s.plugin_settings.get(&name).cloned());
            match found {
                Some(d) => Ok(d.to_val(ctx)),
                None => Ok(Val::UNDEFINED),
            }
        });
        host.ctx().obj_set_str(obj, "getAll", get_all);
        host.ctx().obj_set_str(obj, "get", get_one);
        host.register_module("@gary/config", obj);
        Ok(())
    }

    fn register_state_module(&self, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(2);
        let topics_obj = host.ctx().new_object(self.subscribed_topics.len());
        for topic in &self.subscribed_topics {
            let sig_name = topic_signal_name(topic);
            let sig = host.signal(&sig_name)?;
            host.ctx().obj_set_str(topics_obj, &topic.to_string(), sig);
        }
        let bridge = Arc::clone(&self.bridge);
        let allowed = self.subscribed_topics.clone();
        let latest_fn = host.ctx().new_local_fn("latest", move |ctx, args| {
            let Some(raw) = ctx.as_str(args.get(0)) else {
                return Ok(Val::UNDEFINED);
            };
            let Ok(topic) = Topic::parse(&raw) else {
                return Ok(Val::UNDEFINED);
            };
            if !allowed.contains(&topic) {
                return Ok(Val::UNDEFINED);
            }
            let found = bridge
                .data
                .read()
                .ok()
                .and_then(|s| s.latest_topics.get(&topic).cloned());
            match found {
                Some(d) => Ok(d.to_val(ctx)),
                None => Ok(Val::UNDEFINED),
            }
        });
        host.ctx().obj_set_str(obj, "signals", topics_obj);
        host.ctx().obj_set_str(obj, "latest", latest_fn);
        host.register_module("@gary/state", obj);
        Ok(())
    }

    fn register_log_module(&self, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(3);
        for level in ["info", "warn", "error"] {
            let bridge = Arc::clone(&self.bridge);
            let slot = self.slot.clone();
            let f = host.ctx().new_local_fn(level, move |ctx, args| {
                let msg = ctx
                    .as_str(args.get(0))
                    .unwrap_or_else(|| ctx.format_val(args.get(0)));
                bridge.push_log(LogRecord {
                    slot: slot.clone(),
                    level,
                    message: msg,
                });
                Ok(Val::UNDEFINED)
            });
            host.ctx().obj_set_str(obj, level, f);
        }
        host.register_module("@gary/log", obj);
        Ok(())
    }

    fn register_storage_module(&self, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(6);

        let b_get = Arc::clone(&self.bridge);
        let p_get = self.slot.plugin.clone();
        let get_fn = host.ctx().new_local_fn("get", move |ctx, args| {
            let Some(key) = ctx.as_str(args.get(0)) else {
                return Ok(Val::UNDEFINED);
            };
            match b_get.storage_get(&p_get, &key) {
                Some(v) => Ok(Data::from_json(&v).to_val(ctx)),
                None => Ok(Val::UNDEFINED),
            }
        });

        let b_set = Arc::clone(&self.bridge);
        let p_set = self.slot.plugin.clone();
        let set_fn = host.ctx().new_local_fn("set", move |ctx, args| {
            let Some(key) = ctx.as_str(args.get(0)) else {
                return Err(ctx.type_error("storage.set expects a string key"));
            };
            if key.is_empty() || key.len() > 256 {
                return Err(ctx.error("storage key must be 1..=256 characters"));
            }
            let val = Data::from_val(ctx, args.get(1)).to_json();
            b_set
                .storage_set(&p_set, key, val)
                .map(|()| Val::UNDEFINED)
                .map_err(|e| ctx.error(&e))
        });

        let b_rem = Arc::clone(&self.bridge);
        let p_rem = self.slot.plugin.clone();
        let remove_fn = host.ctx().new_local_fn("remove", move |ctx, args| {
            let Some(key) = ctx.as_str(args.get(0)) else {
                return Ok(Val::from(false));
            };
            b_rem
                .storage_remove(&p_rem, &key)
                .map(Val::from)
                .map_err(|e| ctx.error(&e))
        });

        let b_clr = Arc::clone(&self.bridge);
        let p_clr = self.slot.plugin.clone();
        let clear_fn = host.ctx().new_local_fn("clear", move |ctx, _args| {
            b_clr
                .storage_clear(&p_clr)
                .map(|()| Val::UNDEFINED)
                .map_err(|e| ctx.error(&e))
        });

        let b_keys = Arc::clone(&self.bridge);
        let p_keys = self.slot.plugin.clone();
        let keys_fn = host.ctx().new_local_fn("keys", move |ctx, _args| {
            let keys = b_keys.storage_keys(&p_keys);
            let val = serde_json::to_value(keys).unwrap_or(serde_json::Value::Null);
            Ok(Data::from_json(&val).to_val(ctx))
        });

        let b_all = Arc::clone(&self.bridge);
        let p_all = self.slot.plugin.clone();
        let get_all_fn = host.ctx().new_local_fn("getAll", move |ctx, _args| {
            let all = b_all.storage_get_all(&p_all);
            let val = serde_json::to_value(all).unwrap_or(serde_json::Value::Null);
            Ok(Data::from_json(&val).to_val(ctx))
        });

        host.ctx().obj_set_str(obj, "get", get_fn);
        host.ctx().obj_set_str(obj, "set", set_fn);
        host.ctx().obj_set_str(obj, "remove", remove_fn);
        host.ctx().obj_set_str(obj, "clear", clear_fn);
        host.ctx().obj_set_str(obj, "keys", keys_fn);
        host.ctx().obj_set_str(obj, "getAll", get_all_fn);
        host.register_module("@gary/storage", obj);
        Ok(())
    }
}

/// Canonical signal name registered on `Host` for a subscribed [`Topic`].
#[must_use]
pub fn topic_signal_name(topic: &Topic) -> String {
    format!("topic:{topic}")
}
