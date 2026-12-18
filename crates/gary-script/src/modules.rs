//! Standard `@gary/*` host modules (`@gary/theme`, `@gary/config`, `@gary/state`, `@gary/log`)
//! and extensible capability module registration.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock};

use gary_config::Theme;
use gary_types::{CapabilityName, SlotKey, Topic};
use rune_psychoscript::{Data, Host, JsResult, Val};

/// One structured log line emitted by a plugin via `@gary/log`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRecord {
    pub slot: SlotKey,
    pub level: &'static str,
    pub message: String,
}

/// Shared host state readable synchronously by plugin VMs via `@gary/*` modules.
#[derive(Debug, Default)]
pub struct HostBridgeState {
    pub theme_json: serde_json::Value,
    pub plugin_settings: BTreeMap<String, serde_json::Value>,
    pub latest_topics: BTreeMap<Topic, serde_json::Value>,
    pub logs: Vec<LogRecord>,
}

/// Thread-safe handle shared between the host shell and plugin VMs.
pub type SharedHostBridge = Arc<RwLock<HostBridgeState>>;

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
    /// Creates a shared bridge initialized from a resolved [`Theme`].
    #[must_use]
    pub fn new_bridge(
        theme: &Theme,
        settings: BTreeMap<String, serde_json::Value>,
    ) -> SharedHostBridge {
        let theme_json = serde_json::to_value(theme).unwrap_or(serde_json::Value::Null);
        Arc::new(RwLock::new(HostBridgeState {
            theme_json,
            plugin_settings: settings,
            latest_topics: BTreeMap::new(),
            logs: Vec::new(),
        }))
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
        let obj = host.ctx().new_object(2);
        let get_fn = host.ctx().new_local_fn("get", move |ctx, _args| {
            let val = bridge
                .read()
                .map(|s| s.theme_json.clone())
                .unwrap_or(serde_json::Value::Null);
            Ok(Data::from_json(&val).to_val(ctx))
        });
        host.ctx().obj_set_str(obj, "get", get_fn);
        host.register_module("@gary/theme", obj);
        Ok(())
    }

    fn register_config_module(&self, host: &mut Host<'_>) -> JsResult<()> {
        let bridge = Arc::clone(&self.bridge);
        let obj = host.ctx().new_object(2);
        let get_all = host.ctx().new_local_fn("getAll", move |ctx, _args| {
            let map = bridge
                .read()
                .map(|s| {
                    let obj_map: serde_json::Map<String, serde_json::Value> = s
                        .plugin_settings
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    serde_json::Value::Object(obj_map)
                })
                .unwrap_or(serde_json::Value::Null);
            Ok(Data::from_json(&map).to_val(ctx))
        });
        let bridge2 = Arc::clone(&self.bridge);
        let get_one = host.ctx().new_local_fn("get", move |ctx, args| {
            let key = args.get(0);
            let Some(name) = ctx.as_str(key) else {
                return Ok(Val::UNDEFINED);
            };
            let val = bridge2
                .read()
                .ok()
                .and_then(|s| s.plugin_settings.get(&name).cloned());
            match val {
                Some(v) => Ok(Data::from_json(&v).to_val(ctx)),
                None => Ok(Val::UNDEFINED),
            }
        });
        host.ctx().obj_set_str(obj, "getAll", get_all);
        host.ctx().obj_set_str(obj, "get", get_one);
        host.register_module("@gary/config", obj);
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
            let Some(raw) = ctx.as_str(args.get(0)) else {
                return Ok(Val::UNDEFINED);
            };
            let Ok(topic) = Topic::parse(&raw) else {
                return Ok(Val::UNDEFINED);
            };
            if !allowed.contains(&topic) {
                return Ok(Val::UNDEFINED);
            }
            let val = bridge
                .read()
                .ok()
                .and_then(|s| s.latest_topics.get(&topic).cloned());
            match val {
                Some(v) => Ok(Data::from_json(&v).to_val(ctx)),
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
                if let Ok(mut guard) = bridge.write() {
                    guard.logs.push(LogRecord {
                        slot: slot.clone(),
                        level,
                        message: msg,
                    });
                }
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
