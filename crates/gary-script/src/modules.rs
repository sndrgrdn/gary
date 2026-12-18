//! Standard `@gary/*` host modules (`@gary/theme`, `@gary/config`, `@gary/state`, `@gary/log`)
//! and extensible capability module registration.
//!
//! Hot-path snapshots (`theme`, `plugin_settings`, `latest_topics`) store pre-converted
//! `Arc<rune_psychoscript::Data>` values so plugin reads perform zero JSON re-parsing, and logs
//! live in a separate bounded ring buffer so log writes never block hot-path reads.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, RwLock};

use gary_config::Theme;
use gary_types::{CapabilityName, SlotKey, Topic};
use rune_psychoscript::{Data, Host, JsResult, Val};

const MAX_LOG_RECORDS: usize = 512;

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

/// Shared host bridge splitting read-heavy data snapshots from the append-only bounded log ring.
#[derive(Debug)]
pub struct HostBridge {
    pub data: RwLock<HostBridgeData>,
    pub logs: Mutex<VecDeque<LogRecord>>,
}

impl HostBridge {
    /// Creates a shared bridge initialized from a resolved [`Theme`] and plugin settings.
    #[must_use]
    pub fn new(theme: &Theme, settings: BTreeMap<String, serde_json::Value>) -> Arc<Self> {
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
        })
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

    /// Registers `@gary/theme`, `@gary/config`, `@gary/state`, `@gary/log`, and every allowed
    /// `@gary/<cap>` module inside a freshly booted VM.
    pub fn install(&self, host: &mut Host<'_>) -> JsResult<()> {
        self.register_theme_module(host)?;
        self.register_config_module(host)?;
        self.register_state_module(host)?;
        self.register_log_module(host)?;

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
}

/// Canonical signal name registered on `Host` for a subscribed [`Topic`].
#[must_use]
pub fn topic_signal_name(topic: &Topic) -> String {
    format!("topic:{topic}")
}
