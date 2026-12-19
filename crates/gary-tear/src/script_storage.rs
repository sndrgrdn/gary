//! Adversarial Tear model for `@gary/storage` via `HostBridge` + `PluginVm`: CRUD, coalesced
//! `flush_storage()` persistence across reopen, per-plugin isolation, cross-kind sharing,
//! 512-key limit enforcement, and corrupt JSON file preservation.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::{Palette, Theme};
use gary_script::{
    HostBinder, HostBridge, PluginVm, PluginVmConfig, SharedHostBridge, precompile_sources,
};
use gary_types::{PluginId, PluginKind, SlotKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Sent, Test, TestInfo, World};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

const STORAGE_PLUGIN: &str = r#"
const s = require("@gary/storage");
export const get = (k) => { const v = s.get(k); return { found: v !== undefined, value: v === undefined ? null : v }; };
export const set = (k, v) => { s.set(k, v); return true; };
export const remove = (k) => s.remove(k);
export const clear = () => { s.clear(); return true; };
export const keys = () => s.keys();
export const getAll = () => s.getAll();
export const fillToLimit = () => {
  s.clear();
  for (let i = 0; i < 512; i++) s.set("lim-" + String(i).padStart(3, "0"), i);
  s.set("lim-000", 999);
  const count = s.keys().length;
  let rejected = false;
  try { s.set("lim-overflow", 1); } catch (e) { rejected = String(e).includes("512"); }
  const overwritten = s.get("lim-000");
  s.clear();
  return { count, rejected, overwritten };
};
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TargetSlot {
    AlphaWidget,
    AlphaPanel,
    BetaService,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum StorageAction {
    Set {
        slot: TargetSlot,
        key: String,
        value: Value,
    },
    Get {
        slot: TargetSlot,
        key: String,
    },
    GetAll {
        slot: TargetSlot,
    },
    Keys {
        slot: TargetSlot,
    },
    Remove {
        slot: TargetSlot,
        key: String,
    },
    Clear {
        slot: TargetSlot,
    },
    Flush,
    Reopen {
        explicit_flush: bool,
    },
    InvalidKey {
        slot: TargetSlot,
        empty: bool,
    },
    EnforceKeyLimit,
    TouchCorrupt {
        mode: u8,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StorageState {
    alpha: BTreeMap<String, Value>,
    beta: BTreeMap<String, Value>,
    alpha_dirty: bool,
    beta_dirty: bool,
    seq: u64,
}

impl StorageState {
    fn map(&self, slot: TargetSlot) -> &BTreeMap<String, Value> {
        match slot {
            TargetSlot::AlphaWidget | TargetSlot::AlphaPanel => &self.alpha,
            TargetSlot::BetaService => &self.beta,
        }
    }

    fn map_mut(&mut self, slot: TargetSlot) -> &mut BTreeMap<String, Value> {
        match slot {
            TargetSlot::AlphaWidget | TargetSlot::AlphaPanel => &mut self.alpha,
            TargetSlot::BetaService => &mut self.beta,
        }
    }

    fn mark_dirty(&mut self, slot: TargetSlot) {
        match slot {
            TargetSlot::AlphaWidget | TargetSlot::AlphaPanel => self.alpha_dirty = true,
            TargetSlot::BetaService => self.beta_dirty = true,
        }
    }
}

struct StorageApp {
    root: PathBuf,
    corrupt_path: PathBuf,
    corrupt_bytes: Vec<u8>,
    bridge: SharedHostBridge,
    alpha_widget: PluginVm,
    alpha_panel: PluginVm,
    beta_service: PluginVm,
    corrupt_service: PluginVm,
}

impl StorageApp {
    fn spawn_vm(
        bridge: &SharedHostBridge,
        id: &str,
        kind: PluginKind,
    ) -> Result<PluginVm, Failure> {
        let plugin = PluginId::parse(id)
            .map_err(|e| Failure::assert("open", format!("plugin id {id}: {e}")))?;
        let slot = SlotKey::new(plugin, kind);
        let sources = precompile_sources("index.js", &[("index.js", STORAGE_PLUGIN)])
            .map_err(|e| Failure::assert("open", format!("compile: {e}")))?;
        let binder = HostBinder {
            slot: slot.clone(),
            allowed_uses: BTreeSet::new(),
            subscribed_topics: BTreeSet::new(),
            bridge: bridge.clone(),
            capabilities: None,
        };
        let vm = PluginVm::start(slot, sources, binder, None, PluginVmConfig::default());
        if let Some(err) = vm.error() {
            return Err(Failure::assert("open", format!("vm {id}: {err}")));
        }
        Ok(vm)
    }

    fn boot_all(
        root: &Path,
    ) -> Result<(SharedHostBridge, PluginVm, PluginVm, PluginVm, PluginVm), Failure> {
        let theme = Theme::from_palette(&Palette::default());
        let bridge =
            HostBridge::new_with_storage(&theme, BTreeMap::new(), Some(root.to_path_buf()));
        let aw = Self::spawn_vm(&bridge, "acme.alpha", PluginKind::BarWidget)?;
        let ap = Self::spawn_vm(&bridge, "acme.alpha", PluginKind::Panel)?;
        let bs = Self::spawn_vm(&bridge, "acme.beta", PluginKind::Service)?;
        let cs = Self::spawn_vm(&bridge, "acme.corrupt", PluginKind::Service)?;
        Ok((bridge, aw, ap, bs, cs))
    }

    fn vm(&self, slot: TargetSlot) -> &PluginVm {
        match slot {
            TargetSlot::AlphaWidget => &self.alpha_widget,
            TargetSlot::AlphaPanel => &self.alpha_panel,
            TargetSlot::BetaService => &self.beta_service,
        }
    }
}

struct StorageHost;

impl Host for StorageHost {
    type App = StorageApp;
    type Action = StorageAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, ctx: &HostCtx) -> Result<Self::App, Failure> {
        let n = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("gary-tear-storage-{}-{n}", ctx.seed));
        fs::create_dir_all(&root).map_err(|e| Failure::assert("open", format!("mkdir: {e}")))?;
        let corrupt_path = root.join("acme.corrupt.json");
        let variants: [&[u8]; 3] = [
            b"{broken json!!!",
            b"[1, 2, 3]",
            b"{\"\": \"empty-key-invalid\"}",
        ];
        let corrupt_bytes = variants[(ctx.seed as usize) % variants.len()].to_vec();
        fs::write(&corrupt_path, &corrupt_bytes)
            .map_err(|e| Failure::assert("open", format!("seed corrupt: {e}")))?;
        let (bridge, alpha_widget, alpha_panel, beta_service, corrupt_service) =
            StorageApp::boot_all(&root)?;
        Ok(StorageApp {
            root,
            corrupt_path,
            corrupt_bytes,
            bridge,
            alpha_widget,
            alpha_panel,
            beta_service,
            corrupt_service,
        })
    }

    fn act(
        &self,
        app: &mut Self::App,
        action: Self::Action,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        match action {
            StorageAction::Set { slot, key, value } => {
                app.vm(slot)
                    .call_json("set", &[json!(key), value])
                    .map_err(|e| Failure::assert("set", format!("{e}")))?;
                Ok(json!({ "ok": true }))
            }
            StorageAction::Get { slot, key } => app
                .vm(slot)
                .call_json("get", &[json!(key)])
                .map_err(|e| Failure::assert("get", format!("{e}"))),
            StorageAction::GetAll { slot } => app
                .vm(slot)
                .call_json("getAll", &[])
                .map_err(|e| Failure::assert("get_all", format!("{e}"))),
            StorageAction::Keys { slot } => app
                .vm(slot)
                .call_json("keys", &[])
                .map_err(|e| Failure::assert("keys", format!("{e}"))),
            StorageAction::Remove { slot, key } => {
                let removed = app
                    .vm(slot)
                    .call_json("remove", &[json!(key)])
                    .map_err(|e| Failure::assert("remove", format!("{e}")))?;
                Ok(json!({ "removed": removed }))
            }
            StorageAction::Clear { slot } => {
                app.vm(slot)
                    .call_json("clear", &[])
                    .map_err(|e| Failure::assert("clear", format!("{e}")))?;
                Ok(json!({ "ok": true }))
            }
            StorageAction::Flush => {
                let count = app
                    .bridge
                    .flush_storage()
                    .map_err(|e| Failure::assert("flush", format!("{e:?}")))?;
                Ok(json!({ "flushed": count }))
            }
            StorageAction::Reopen { explicit_flush } => {
                if explicit_flush {
                    app.bridge
                        .flush_storage()
                        .map_err(|e| Failure::assert("reopen_flush", format!("{e:?}")))?;
                }
                // Replace VMs and bridge, dropping the old bridge so Drop flush runs before fresh load.
                let (b1, aw1, ap1, bs1, cs1) = StorageApp::boot_all(&app.root)?;
                app.alpha_widget = aw1;
                app.alpha_panel = ap1;
                app.beta_service = bs1;
                app.corrupt_service = cs1;
                drop(std::mem::replace(&mut app.bridge, b1));
                let (b2, aw2, ap2, bs2, cs2) = StorageApp::boot_all(&app.root)?;
                app.bridge = b2;
                app.alpha_widget = aw2;
                app.alpha_panel = ap2;
                app.beta_service = bs2;
                app.corrupt_service = cs2;
                Ok(json!({ "reopened": true }))
            }
            StorageAction::InvalidKey { slot, empty } => {
                let bad = if empty {
                    String::new()
                } else {
                    "x".repeat(257)
                };
                Ok(
                    json!({ "rejected": app.vm(slot).call_json("set", &[json!(bad), json!(1)]).is_err() }),
                )
            }
            StorageAction::EnforceKeyLimit => app
                .beta_service
                .call_json("fillToLimit", &[])
                .map_err(|e| Failure::assert("key_limit", format!("{e}"))),
            StorageAction::TouchCorrupt { mode } => {
                let res = match mode % 6 {
                    0 => app.corrupt_service.call_json("get", &[json!("a")]),
                    1 => app.corrupt_service.call_json("getAll", &[]),
                    2 => app.corrupt_service.call_json("keys", &[]),
                    3 => app
                        .corrupt_service
                        .call_json("set", &[json!("a"), json!(1)]),
                    4 => app.corrupt_service.call_json("remove", &[json!("a")]),
                    _ => app.corrupt_service.call_json("clear", &[]),
                };
                let disk = fs::read(&app.corrupt_path)
                    .map_err(|e| Failure::assert("corrupt_read", format!("{e}")))?;
                Ok(json!({ "errored": res.is_err(), "preserved": disk == app.corrupt_bytes }))
            }
        }
    }

    fn close(&self, app: Self::App, _ctx: &HostCtx) {
        let root = app.root.clone();
        drop(app);
        drop(fs::remove_dir_all(&root));
    }
}

pub struct ScriptStorageTest;

impl Test for ScriptStorageTest {
    type State = StorageState;
    type Action = StorageAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "script-storage".to_owned(),
            description: Some(
                "@gary/storage CRUD, flush/reopen, isolation, cross-kind sharing, 512 limit, corrupt safety"
                    .to_owned(),
            ),
            max_steps: Some(24),
            bug: None,
            services: None,
            hosts: vec![],
            concurrency: None,
            allow_pending: None,
            processes: Some(1),
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("storage", StorageHost)
    }

    fn state(&self) -> Self::State {
        StorageState::default()
    }

    fn choices(&self, w: &World<'_, Self::State>) -> Vec<Choice<Self::Action>> {
        let keys = ["k0", "k1", "k2", "unicode-🔑"];
        let key = keys[(w.state.seq as usize) % keys.len()].to_owned();
        let vals = [
            json!("hello"),
            json!(w.state.seq),
            json!(true),
            Value::Null,
            json!({ "nested": [1, w.state.seq] }),
        ];
        let val = vals[(w.state.seq as usize) % vals.len()].clone();
        let mut out = Vec::new();
        for slot in [
            TargetSlot::AlphaWidget,
            TargetSlot::AlphaPanel,
            TargetSlot::BetaService,
        ] {
            out.push(
                Choice::exact(StorageAction::Set {
                    slot,
                    key: key.clone(),
                    value: val.clone(),
                })
                .weight(3),
            );
            out.push(
                Choice::exact(StorageAction::Get {
                    slot,
                    key: key.clone(),
                })
                .weight(2),
            );
            out.push(
                Choice::exact(StorageAction::Remove {
                    slot,
                    key: key.clone(),
                })
                .weight(2),
            );
            out.push(Choice::exact(StorageAction::GetAll { slot }).weight(1));
            out.push(Choice::exact(StorageAction::Keys { slot }).weight(1));
            out.push(Choice::exact(StorageAction::Clear { slot }).weight(1));
        }
        out.extend([
            Choice::exact(StorageAction::Flush).weight(2),
            Choice::exact(StorageAction::Reopen {
                explicit_flush: true,
            })
            .weight(1),
            Choice::exact(StorageAction::Reopen {
                explicit_flush: false,
            })
            .weight(1),
            Choice::exact(StorageAction::InvalidKey {
                slot: TargetSlot::AlphaWidget,
                empty: true,
            })
            .weight(1),
            Choice::exact(StorageAction::InvalidKey {
                slot: TargetSlot::BetaService,
                empty: false,
            })
            .weight(1),
            Choice::exact(StorageAction::EnforceKeyLimit).weight(1),
            Choice::exact(StorageAction::TouchCorrupt {
                mode: (w.state.seq % 6) as u8,
            })
            .weight(2),
        ]);
        out
    }

    fn act(&self, w: &mut World<'_, Self::State>, action: Self::Action) -> Result<(), Failure> {
        w.state.seq += 1;
        w.send("storage", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, Self::State>,
        sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let action: StorageAction = sent.decode()?;
        match action {
            StorageAction::Set { slot, key, value } => {
                w.state.map_mut(slot).insert(key, value);
                w.state.mark_dirty(slot);
            }
            StorageAction::Get { slot, key } => {
                let want = match w.state.map(slot).get(&key) {
                    Some(v) => json!({ "found": true, "value": v }),
                    None => json!({ "found": false, "value": null }),
                };
                if reply != want {
                    return Err(Failure::mismatch("storage_get", want, reply));
                }
            }
            StorageAction::GetAll { slot } => {
                let want = Value::Object(
                    w.state
                        .map(slot)
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                );
                if reply != want {
                    return Err(Failure::mismatch("storage_get_all", want, reply));
                }
            }
            StorageAction::Keys { slot } => {
                let want: Vec<&String> = w.state.map(slot).keys().collect();
                if reply != json!(want) {
                    return Err(Failure::mismatch("storage_keys", want, reply));
                }
            }
            StorageAction::Remove { slot, key } => {
                let present = w.state.map_mut(slot).remove(&key).is_some();
                if present {
                    w.state.mark_dirty(slot);
                }
                if reply.get("removed").and_then(Value::as_bool) != Some(present) {
                    return Err(Failure::mismatch("storage_remove", present, reply));
                }
            }
            StorageAction::Clear { slot } => {
                w.state.map_mut(slot).clear();
                w.state.mark_dirty(slot);
            }
            StorageAction::Flush => {
                let want = usize::from(w.state.alpha_dirty) + usize::from(w.state.beta_dirty);
                let got = reply.get("flushed").and_then(Value::as_u64).unwrap_or(999) as usize;
                if got != want {
                    return Err(Failure::mismatch("flush_count", want, got));
                }
                w.state.alpha_dirty = false;
                w.state.beta_dirty = false;
            }
            StorageAction::Reopen { .. } => {
                w.state.alpha_dirty = false;
                w.state.beta_dirty = false;
            }
            StorageAction::InvalidKey { .. } => {
                if reply.get("rejected").and_then(Value::as_bool) != Some(true) {
                    return Err(Failure::assert(
                        "invalid_key",
                        "invalid storage key accepted",
                    ));
                }
            }
            StorageAction::EnforceKeyLimit => {
                let want = json!({ "count": 512, "rejected": true, "overwritten": 999 });
                if reply != want {
                    return Err(Failure::mismatch("key_limit", want, reply));
                }
                w.state.beta.clear();
                w.state.beta_dirty = true;
            }
            StorageAction::TouchCorrupt { .. } => {
                if reply != json!({ "errored": true, "preserved": true }) {
                    return Err(Failure::assert("corrupt_safety", format!("{reply}")));
                }
            }
        }
        Ok(())
    }

    fn check(&self, w: &World<'_, Self::State>) -> Result<(), Failure> {
        let app = w.app::<StorageApp>("storage");
        let disk = fs::read(&app.corrupt_path)
            .map_err(|e| Failure::assert("corrupt_exists", format!("{e}")))?;
        if disk != app.corrupt_bytes {
            return Err(Failure::assert(
                "corrupt_unchanged",
                "corrupt file altered on disk",
            ));
        }
        let aw = app
            .alpha_widget
            .call_json("getAll", &[])
            .map_err(|e| Failure::assert("aw", format!("{e}")))?;
        let ap = app
            .alpha_panel
            .call_json("getAll", &[])
            .map_err(|e| Failure::assert("ap", format!("{e}")))?;
        let bs = app
            .beta_service
            .call_json("getAll", &[])
            .map_err(|e| Failure::assert("bs", format!("{e}")))?;
        let want_a = Value::Object(
            w.state
                .alpha
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        );
        let want_b = Value::Object(
            w.state
                .beta
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        );
        if aw != want_a || ap != want_a {
            return Err(Failure::mismatch(
                "cross_kind_alpha",
                want_a,
                json!([aw, ap]),
            ));
        }
        if bs != want_b {
            return Err(Failure::mismatch("isolated_beta", want_b, bs));
        }
        if let Ok(entries) = fs::read_dir(&app.root) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_str()
                    .is_some_and(|n| n.ends_with(".tmp"))
                {
                    return Err(Failure::assert(
                        "no_tmp_leftovers",
                        format!("{}", entry.path().display()),
                    ));
                }
            }
        }
        Ok(())
    }
}
