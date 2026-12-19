//! Standard `@gary/*` host modules (`@gary/theme`, `@gary/config`, `@gary/state`, `@gary/log`,
//! `@gary/storage`) and extensible capability module registration.
//!
//! Hot-path snapshots (`theme`, `plugin_settings`, `latest_topics`) store pre-converted
//! `Arc<rune_psychoscript::Data>` values so plugin reads perform zero JSON re-parsing, and logs
//! live in a separate bounded ring buffer so log writes never block hot-path reads. Storage
//! coalesces writes in memory per plugin and flushes atomically on [`HostBridge::flush_storage`]
//! or drop.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use gary_config::Theme;
use gary_types::{CapabilityName, PluginId, PluginKind, SlotKey, Topic};
use rune_psychoscript::{Completer, Data, Host, JsResult, Val};

use crate::serde_bridge::serialize_to_data;

mod storage;
mod theme_tokens;

pub use storage::PluginStorageEntry;
use storage::StorageStore;
use theme_tokens::compute_theme_tokens;

const MAX_LOG_RECORDS: usize = 512;

/// Cross-slot / cross-plugin RPC invocation queued by `@gary/state.call`.
#[derive(Debug)]
pub struct PluginCallRequest {
    pub caller: SlotKey,
    pub plugin: PluginId,
    pub kind: Option<PluginKind>,
    pub method: String,
    pub args: Vec<Data>,
    pub completer: Completer,
}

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
    pub theme_tokens: Arc<Data>,
    pub plugin_settings: BTreeMap<String, Arc<Data>>,
    pub per_plugin_settings: BTreeMap<PluginId, BTreeMap<String, Arc<Data>>>,
    pub latest_topics: BTreeMap<Topic, Arc<Data>>,
}

/// Shared host bridge splitting read-heavy data snapshots from logs and per-plugin storage.
pub struct HostBridge {
    pub data: RwLock<HostBridgeData>,
    pub logs: Mutex<VecDeque<LogRecord>>,
    storage: Mutex<StorageStore>,
    published: Mutex<Vec<(PluginId, Arc<Data>)>>,
    calls: Mutex<VecDeque<PluginCallRequest>>,
    on_publish: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl std::fmt::Debug for HostBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostBridge").finish_non_exhaustive()
    }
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
        let theme_data = Arc::new(serialize_to_data(theme).unwrap_or(Data::Nil));
        let theme_tokens = Arc::new(compute_theme_tokens(theme));
        let plugin_settings = settings
            .into_iter()
            .map(|(key, value)| (key, Arc::new(Data::from_json(&value))))
            .collect();
        Arc::new(Self {
            data: RwLock::new(HostBridgeData {
                theme_data,
                theme_tokens,
                plugin_settings,
                per_plugin_settings: BTreeMap::new(),
                latest_topics: BTreeMap::new(),
            }),
            logs: Mutex::new(VecDeque::with_capacity(64)),
            storage: Mutex::new(StorageStore::new(storage_root)),
            published: Mutex::new(Vec::new()),
            calls: Mutex::new(VecDeque::new()),
            on_publish: Mutex::new(None),
        })
    }

    /// Replaces the live theme snapshot seen by `@gary/theme.get()` and `@gary/theme.tokens()`.
    pub fn set_theme(&self, theme: &Theme) {
        let data = Arc::new(serialize_to_data(theme).unwrap_or(Data::Nil));
        let tokens = Arc::new(compute_theme_tokens(theme));
        if let Ok(mut guard) = self.data.write() {
            guard.theme_data = data;
            guard.theme_tokens = tokens;
        }
    }

    /// Replaces the per-plugin settings maps seen by `@gary/config.get()` and `getAll()`.
    pub fn set_all_plugin_settings(
        &self,
        settings: BTreeMap<PluginId, BTreeMap<String, serde_json::Value>>,
    ) {
        let converted = settings
            .into_iter()
            .map(|(plugin, map)| {
                let inner = map
                    .into_iter()
                    .map(|(key, value)| (key, Arc::new(Data::from_json(&value))))
                    .collect();
                (plugin, inner)
            })
            .collect();
        if let Ok(mut guard) = self.data.write() {
            guard.per_plugin_settings = converted;
        }
    }

    /// Updates a topic's latest cached [`Data`] once per publication.
    pub fn set_latest_topic(&self, topic: Topic, data: Arc<Data>) {
        if let Ok(mut guard) = self.data.write() {
            guard.latest_topics.insert(topic, data);
        }
    }

    /// Registers a wake callback fired immediately whenever a plugin publishes a topic update.
    pub fn set_on_publish(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut slot) = self.on_publish.lock() {
            *slot = Some(cb);
        }
    }

    /// Queues a plugin-published topic payload and caches its latest value immediately.
    pub fn push_published(&self, plugin: PluginId, data: Data) {
        let data = Arc::new(data);
        self.set_latest_topic(Topic::Plugin(plugin.clone()), Arc::clone(&data));
        if let Ok(mut queue) = self.published.lock() {
            queue.push((plugin, data));
        }
        let cb = self.on_publish.lock().ok().and_then(|guard| guard.clone());
        if let Some(wake) = cb {
            wake();
        }
    }

    /// Drains all plugin-published topic payloads queued since the last drain.
    #[must_use]
    pub fn drain_published(&self) -> Vec<(PluginId, Arc<Data>)> {
        self.published
            .lock()
            .map(|mut queue| std::mem::take(&mut *queue))
            .unwrap_or_default()
    }

    /// Queues a cross-slot / cross-plugin RPC request and wakes the host loop.
    pub fn push_call(&self, req: PluginCallRequest) {
        if let Ok(mut queue) = self.calls.lock() {
            queue.push_back(req);
        }
        let cb = self.on_publish.lock().ok().and_then(|guard| guard.clone());
        if let Some(wake) = cb {
            wake();
        }
    }

    /// Drains all queued plugin RPC requests.
    #[must_use]
    pub fn drain_calls(&self) -> Vec<PluginCallRequest> {
        self.calls
            .lock()
            .map(|mut queue| queue.drain(..).collect())
            .unwrap_or_default()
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
            .map(|guard| guard.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Drains and returns all buffered log records in FIFO order.
    #[must_use]
    pub fn drain_logs(&self) -> Vec<LogRecord> {
        self.logs
            .lock()
            .map(|mut guard| guard.drain(..).collect())
            .unwrap_or_default()
    }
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

    fn register_state_module(&self, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(4);
        let topics_obj = host.ctx().new_object(self.subscribed_topics.len());
        for topic in &self.subscribed_topics {
            let sig_name = topic_signal_name(topic);
            let sig = host.signal(&sig_name)?;
            host.ctx().obj_set_str(topics_obj, &topic.to_string(), sig);
        }
        let bridge = Arc::clone(&self.bridge);
        let allowed = self.subscribed_topics.clone();
        let latest_fn = host.ctx().new_local_fn("latest", move |ctx, args| {
            let found = ctx
                .with_str(args.get(0), |raw| {
                    let Ok(topic) = Topic::parse(raw) else {
                        return None;
                    };
                    if !allowed.contains(&topic) {
                        return None;
                    }
                    bridge
                        .data
                        .read()
                        .ok()
                        .and_then(|state| state.latest_topics.get(&topic).cloned())
                })
                .flatten();
            match found {
                Some(data) => Ok(data.to_val(ctx)),
                None => Ok(Val::UNDEFINED),
            }
        });
        let pub_bridge = Arc::clone(&self.bridge);
        let pub_plugin = self.slot.plugin.clone();
        let publish_fn = host.ctx().new_local_fn("publish", move |ctx, args| {
            let data = Data::from_val(ctx, args.get(0));
            pub_bridge.push_published(pub_plugin.clone(), data);
            Ok(Val::UNDEFINED)
        });
        let call_bridge = Arc::clone(&self.bridge);
        let caller_slot = self.slot.clone();
        let call_fn = host.async_function("call", move |ctx, args, completer| {
            let Some(&first) = args.first() else {
                completer.reject("state.call expects a method name or { plugin?, kind? } target");
                return Ok(());
            };
            let (plugin, kind, method_idx) = if ctx.is_plain_object(first) {
                let plugin = match ctx
                    .obj_get_str(first, "plugin")
                    .and_then(|value| {
                        ctx.with_str(value, |raw| {
                            if raw.is_empty() {
                                None
                            } else {
                                Some(
                                    PluginId::parse(raw)
                                        .map_err(|err| (raw.to_owned(), err.to_string())),
                                )
                            }
                        })
                    })
                    .flatten()
                {
                    None => caller_slot.plugin.clone(),
                    Some(Ok(id)) => id,
                    Some(Err((raw, err))) => {
                        completer.reject(format!("invalid target plugin {raw}: {err}"));
                        return Ok(());
                    }
                };
                let kind = match ctx
                    .obj_get_str(first, "kind")
                    .and_then(|value| {
                        ctx.with_str(value, |raw| {
                            if raw.is_empty() {
                                None
                            } else {
                                Some(PluginKind::parse(raw).map_err(|_| raw.to_owned()))
                            }
                        })
                    })
                    .flatten()
                {
                    None => None,
                    Some(Ok(kind)) => Some(kind),
                    Some(Err(raw)) => {
                        completer.reject(format!("unknown kind {raw}"));
                        return Ok(());
                    }
                };
                (plugin, kind, 1usize)
            } else {
                (caller_slot.plugin.clone(), None, 0usize)
            };
            let Some(method_val) = args.get(method_idx).copied() else {
                completer.reject("state.call expects a method name string");
                return Ok(());
            };
            let Some(method) = ctx.with_str(method_val, |text| text.to_owned()) else {
                completer.reject("state.call method name must be a string");
                return Ok(());
            };
            let call_args: Vec<Data> = args
                .iter()
                .skip(method_idx + 1)
                .map(|&value| Data::from_val(ctx, value))
                .collect();
            call_bridge.push_call(PluginCallRequest {
                caller: caller_slot.clone(),
                plugin,
                kind,
                method,
                args: call_args,
                completer,
            });
            Ok(())
        })?;
        host.ctx().obj_set_str(obj, "signals", topics_obj);
        host.ctx().obj_set_str(obj, "latest", latest_fn);
        host.ctx().obj_set_str(obj, "publish", publish_fn);
        host.ctx().obj_set_str(obj, "call", call_fn);
        host.register_module("@gary/state", obj);
        Ok(())
    }
}

/// Canonical signal name registered on `Host` for a subscribed [`Topic`].
#[must_use]
pub fn topic_signal_name(topic: &Topic) -> String {
    format!("topic:{topic}")
}
