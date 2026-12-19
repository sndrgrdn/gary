#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::sync::Arc;

use gary_config::{Palette, Theme};
use gary_script::{
    HostBinder, HostBridge, PluginCallRequest, PluginStorageEntry, PluginVm, PluginVmConfig,
    precompile_sources,
};
use gary_types::{
    CapabilityName, ClockSnapshot, PluginId, PluginKind, SlotKey, Topic, TopicCapability,
    TopicPayload,
};
use rune_psychoscript::Data;

fn test_bridge(root: Option<std::path::PathBuf>) -> Arc<HostBridge> {
    HostBridge::new_with_storage(
        &Theme::from_palette(&Palette::default()),
        BTreeMap::new(),
        root,
    )
}

fn binder(slot: SlotKey, bridge: Arc<HostBridge>, topics: BTreeSet<Topic>) -> HostBinder {
    HostBinder {
        slot,
        allowed_uses: BTreeSet::new(),
        subscribed_topics: topics,
        bridge,
        capabilities: None,
    }
}

#[test]
fn storage_entry_invariants_reject_malformed_states() {
    assert!(PluginStorageEntry::Unloaded.check_invariants().is_ok());
    assert!(
        PluginStorageEntry::Clean(BTreeMap::new())
            .check_invariants()
            .is_ok()
    );
    assert!(
        PluginStorageEntry::Dirty {
            values: BTreeMap::new(),
            last_error: Some("disk full".to_owned()),
        }
        .check_invariants()
        .is_ok()
    );
    assert!(
        PluginStorageEntry::Corrupt {
            error: String::new()
        }
        .check_invariants()
        .is_err()
    );
    assert!(
        PluginStorageEntry::Dirty {
            values: BTreeMap::new(),
            last_error: Some(String::new()),
        }
        .check_invariants()
        .is_err()
    );
    let mut too_many = BTreeMap::new();
    for index in 0..=512 {
        too_many.insert(format!("k{index}"), Arc::new(Data::Nil));
    }
    assert!(
        PluginStorageEntry::Clean(too_many)
            .check_invariants()
            .is_err()
    );
    let mut bad_key = BTreeMap::new();
    bad_key.insert(String::new(), Arc::new(Data::Nil));
    assert!(
        PluginStorageEntry::Clean(bad_key)
            .check_invariants()
            .is_err()
    );
}

#[test]
fn hot_state_hooks_run_exactly_once_per_reload() {
    let slot = SlotKey::new(
        PluginId::parse("wave.hooks").expect("id"),
        PluginKind::Service,
    );
    let bridge = test_bridge(None);
    let code = r#"
const storage = require("@gary/storage");
export function saveHotState() {
  const count = storage.get("saveCalls") ?? 0;
  storage.set("saveCalls", count + 1);
  return { marker: 7 };
}
export function loadHotState(state) {
  const count = storage.get("loadCalls") ?? 0;
  storage.set("loadCalls", count + 1);
  if (state && state.marker === 7) {
    storage.set("loadedMarker", true);
  }
}
export function counts() {
  return storage.getAll();
}
"#;
    let sources = precompile_sources("hooks.ts", &[("hooks.ts", code)]).expect("precompile");
    let vm = PluginVm::start(
        slot.clone(),
        sources.clone(),
        binder(slot, bridge, BTreeSet::new()),
        None,
        PluginVmConfig::default(),
    );
    assert!(vm.error().is_none(), "boot: {:?}", vm.error());
    let first = vm.reload(sources.clone()).expect("reload one");
    assert!(first.hot_state_preserved);
    let counts = vm.call_json("counts", &[]).expect("counts");
    assert_eq!(counts["saveCalls"], 1, "saveHotState must run once");
    assert_eq!(counts["loadCalls"], 1, "loadHotState must run once");
    assert_eq!(counts["loadedMarker"], true);

    let second = vm.reload(sources).expect("reload two");
    assert!(second.hot_state_preserved);
    let counts = vm.call_json("counts", &[]).expect("counts after two");
    assert_eq!(counts["saveCalls"], 2);
    assert_eq!(counts["loadCalls"], 2);
}

#[test]
fn storage_coalesces_writes_in_memory_and_flushes_on_drop() {
    let tmp = std::env::temp_dir().join(format!("gary-wave2b-drop-{}", std::process::id()));
    drop(fs::remove_dir_all(&tmp));
    assert!(fs::create_dir_all(&tmp).is_ok());
    let slot = SlotKey::new(
        PluginId::parse("wave.drop").expect("id"),
        PluginKind::Service,
    );
    let bridge = test_bridge(Some(tmp.clone()));
    let code = r#"
const storage = require("@gary/storage");
export function writeMany() {
  for (let i = 0; i < 10; i++) storage.set("k" + i, { i });
  storage.remove("k3");
  return { keys: storage.keys(), all: storage.getAll() };
}
export function get(k) { return storage.get(k) ?? null; }
"#;
    let sources = precompile_sources("store.ts", &[("store.ts", code)]).expect("precompile");
    let vm = PluginVm::start(
        slot.clone(),
        sources,
        binder(slot, Arc::clone(&bridge), BTreeSet::new()),
        None,
        PluginVmConfig::default(),
    );
    let out = vm.call_json("writeMany", &[]).expect("write many");
    assert_eq!(out["all"]["k9"]["i"], 9);
    assert!(
        !tmp.join("wave.drop.json").exists(),
        "no synchronous disk writes"
    );

    drop(vm);
    drop(bridge);
    let saved = fs::read_to_string(tmp.join("wave.drop.json")).expect("dropped bridge flushed");
    assert!(!saved.contains('\n'), "compact JSON");

    let fresh = test_bridge(Some(tmp.clone()));
    let slot2 = SlotKey::new(
        PluginId::parse("wave.drop").expect("id"),
        PluginKind::Service,
    );
    let sources = precompile_sources("store.ts", &[("store.ts", code)]).expect("precompile");
    let vm2 = PluginVm::start(
        slot2.clone(),
        sources,
        binder(slot2, fresh, BTreeSet::new()),
        None,
        PluginVmConfig::default(),
    );
    assert_eq!(
        vm2.call_json("get", &[serde_json::json!("k9")])
            .expect("get"),
        serde_json::json!({"i": 9})
    );
    assert_eq!(
        vm2.call_json("get", &[serde_json::json!("k3")])
            .expect("removed"),
        serde_json::Value::Null
    );
    drop(fs::remove_dir_all(tmp));
}

#[test]
fn corrupt_storage_file_is_preserved_and_surfaces_explicit_error() {
    let tmp = std::env::temp_dir().join(format!("gary-wave2b-corrupt-{}", std::process::id()));
    drop(fs::remove_dir_all(&tmp));
    assert!(fs::create_dir_all(&tmp).is_ok());
    let plugin = PluginId::parse("wave.corrupt").expect("id");
    let path = tmp.join("wave.corrupt.json");
    fs::write(&path, "{ definitely not json").expect("write corrupt");
    let slot = SlotKey::new(plugin, PluginKind::Service);
    let bridge = test_bridge(Some(tmp.clone()));
    let code = r#"
const storage = require("@gary/storage");
export function read() { return storage.get("x"); }
export function all() { return storage.getAll(); }
export function write() { storage.set("x", 1); return true; }
"#;
    let sources = precompile_sources("corrupt.ts", &[("corrupt.ts", code)]).expect("precompile");
    let vm = PluginVm::start(
        slot.clone(),
        sources,
        binder(slot, Arc::clone(&bridge), BTreeSet::new()),
        None,
        PluginVmConfig::default(),
    );
    let err = vm
        .call_json("read", &[])
        .expect_err("read must surface corrupt error");
    assert!(err.message.contains("corrupt"), "error: {}", err.message);
    let err = vm
        .call_json("all", &[])
        .expect_err("getAll must surface corrupt error");
    assert!(err.message.contains("corrupt"));
    let err = vm
        .call_json("write", &[])
        .expect_err("write must not wipe corrupt file");
    assert!(err.message.contains("corrupt"));
    assert_eq!(bridge.flush_storage().expect("nothing dirty"), 0);
    assert_eq!(
        fs::read_to_string(&path).expect("still there"),
        "{ definitely not json"
    );
    drop(fs::remove_dir_all(tmp));
}

#[test]
fn state_publish_and_call_queue_data_without_json_values() {
    let slot = SlotKey::new(
        PluginId::parse("wave.state").expect("id"),
        PluginKind::Service,
    );
    let bridge = test_bridge(None);
    let code = r#"
const state = require("@gary/state");
export function publish(value) {
  state.publish(value);
  return true;
}
export function callOther() {
  state.call("other.echo", { a: 1 }, [true, "x"]);
  return "queued";
}
"#;
    let sources = precompile_sources("state.ts", &[("state.ts", code)]).expect("precompile");
    let vm = PluginVm::start(
        slot.clone(),
        sources,
        binder(slot, Arc::clone(&bridge), BTreeSet::new()),
        None,
        PluginVmConfig::default(),
    );
    assert_eq!(
        vm.call_data(
            "publish",
            vec![Data::Map(BTreeMap::from([(
                "n".to_owned(),
                Data::Integer(3)
            )]))]
        )
        .expect("publish"),
        Data::Bool(true)
    );
    let published = bridge.drain_published();
    assert_eq!(published.len(), 1);
    assert_eq!(published[0].0, PluginId::parse("wave.state").expect("id"));
    assert_eq!(published[0].1.get("n"), &Data::Integer(3));
    assert_eq!(
        vm.call_json("callOther", &[]).expect("call"),
        serde_json::json!("queued")
    );
    let calls: Vec<PluginCallRequest> = bridge.drain_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].method, "other.echo");
    assert_eq!(calls[0].args.len(), 2);
    assert_eq!(calls[0].args[0].get("a"), &Data::Integer(1));
    assert_eq!(
        calls[0].args[1],
        Data::List(vec![Data::Bool(true), Data::String("x".to_owned())])
    );
}

#[test]
fn deliver_topic_payload_uses_typed_data_without_json() {
    let plugin = PluginId::parse("wave.topic").expect("id");
    let slot = SlotKey::new(plugin, PluginKind::Service);
    let bridge = test_bridge(None);
    let clock_topic = Topic::Capability(TopicCapability::new(CapabilityName::Clock).expect("cap"));
    let mut topics = BTreeSet::new();
    topics.insert(clock_topic.clone());
    let code = r#"
const state = require("@gary/state");
let lastTick = -1;
state.signals["clock"].Connect((value) => { lastTick = value.unix; });
export function tick() { return lastTick; }
"#;
    let sources = precompile_sources("topic.ts", &[("topic.ts", code)]).expect("precompile");
    let vm = PluginVm::start(
        slot.clone(),
        sources,
        binder(slot, bridge, topics),
        None,
        PluginVmConfig::default(),
    );
    let payload = TopicPayload::Clock(ClockSnapshot {
        unix: 1234,
        hour: 1,
        minute: 2,
        second: 3,
        text: Arc::from("01:02"),
        formatted: Arc::from("01:02"),
    });
    assert!(vm.deliver_topic_payload(&clock_topic, &payload));
    let mut tx = rune::Tx::default();
    while vm.poll(0.016, &mut tx) {}
    assert_eq!(
        vm.call_json("tick", &[]).expect("tick"),
        serde_json::json!(1234)
    );
}
