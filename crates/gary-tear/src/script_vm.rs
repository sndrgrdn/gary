use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use gary_config::{Palette, Theme};
use gary_script::{HostBinder, PluginVm, PluginVmConfig, precompile_sources};
use gary_types::{CapabilityName, PluginId, PluginKind, SlotKey, Topic, TopicCapability};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum VmAction {
    Inc,
    DeliverClock { tick: u64 },
    ReloadValid { version: u32 },
    ReloadSyntaxError,
    ReloadRuntimeThrow,
    ReloadInfiniteLoop,
    CallInfiniteLoop,
    TrimIdle,
}

const SRC_V1: &str = r#"
let counter = 0;
let lastTick = -1;
export function saveHotState() { return { counter, lastTick }; }
export function loadHotState(s) {
  if (s && typeof s.counter === "number") counter = s.counter;
  if (s && typeof s.lastTick === "number") lastTick = s.lastTick;
}
export function inc() { counter += 1; return { version: 1, counter, lastTick }; }
export function onTopic(topic, val) {
  if (val && typeof val.tick === "number") lastTick = val.tick;
}
export function spin() { while (true) {} }
"#;

const SRC_V2: &str = r#"
let counter = 0;
let lastTick = -1;
export function saveHotState() { return { counter, lastTick }; }
export function loadHotState(s) {
  if (s && typeof s.counter === "number") counter = s.counter;
  if (s && typeof s.lastTick === "number") lastTick = s.lastTick;
}
export function inc() { counter += 1; return { version: 2, counter, lastTick }; }
export function onTopic(topic, val) {
  if (val && typeof val.tick === "number") lastTick = val.tick;
}
export function spin() { while (true) {} }
"#;

const SRC_SYNTAX_ERR: &str = "export function inc( { broken";
const SRC_RUNTIME_THROW: &str = "throw new Error('boot boom'); export function inc() { return 0; }";
const SRC_INFINITE_BOOT: &str = "while (true) {} export function inc() { return 0; }";

pub struct VmApp {
    vm: PluginVm,
    expected_counter: i64,
    clock_topic: Topic,
    watchdog_tripped: bool,
}

impl VmApp {
    fn open() -> Result<Self, Failure> {
        let slot = SlotKey::new(
            PluginId::parse("tear.vm").map_err(|e| Failure::assert("id", e.to_string()))?,
            PluginKind::Service,
        );
        let clock_topic = Topic::Capability(
            TopicCapability::new(CapabilityName::Clock)
                .map_err(|e| Failure::assert("topic", e.to_string()))?,
        );
        let mut subscribed_topics = BTreeSet::new();
        subscribed_topics.insert(clock_topic.clone());
        let bridge =
            HostBinder::new_bridge(&Theme::from_palette(&Palette::default()), BTreeMap::new());
        let binder = HostBinder {
            slot: slot.clone(),
            allowed_uses: BTreeSet::new(),
            subscribed_topics,
            bridge,
            capabilities: None,
        };
        let sources = precompile_sources("svc.ts", &[("svc.ts", SRC_V1)])
            .map_err(|e| Failure::assert("precompile", e.message))?;
        let cfg = PluginVmConfig {
            time_limit: Duration::from_millis(80),
            ..PluginVmConfig::default()
        };
        let vm = PluginVm::start(slot, sources, binder, None, cfg);
        if let Some(err) = vm.error() {
            return Err(Failure::assert("vm-boot", err.message));
        }
        Ok(Self {
            vm,
            expected_counter: 0,
            clock_topic,
            watchdog_tripped: false,
        })
    }

    fn apply(&mut self, action: VmAction) -> Result<Value, Failure> {
        match action {
            VmAction::Inc => {
                let res = self.vm.call_json("inc", &[]);
                if self.watchdog_tripped {
                    return Ok(json!({ "after_watchdog": res.is_ok() }));
                }
                let val = res.map_err(|e| {
                    Failure::assert(
                        "inc-failed-keep-last-good",
                        format!("inc() failed when VM should be healthy: {}", e.message),
                    )
                })?;
                self.expected_counter += 1;
                let got = val["counter"].as_i64().unwrap_or(-999);
                if got != self.expected_counter {
                    return Err(Failure::mismatch(
                        "hot-state-counter-lost",
                        self.expected_counter,
                        got,
                    ));
                }
                Ok(val)
            }
            VmAction::DeliverClock { tick } => {
                let data = Arc::new(rune_psychoscript::Data::from_json(&json!({ "tick": tick })));
                let delivered = self.vm.deliver_topic_data(&self.clock_topic, &data);
                Ok(json!({ "delivered": delivered }))
            }
            VmAction::ReloadValid { version } => {
                let src = if version == 2 { SRC_V2 } else { SRC_V1 };
                let sources = precompile_sources("svc.ts", &[("svc.ts", src)])
                    .map_err(|e| Failure::assert("precompile", e.message))?;
                self.vm.reload(sources).map_err(|e| {
                    Failure::assert(
                        "valid-reload-failed",
                        format!("valid reload failed: {}", e.message),
                    )
                })?;
                if self.watchdog_tripped {
                    // After watchdog kill, old JS state is gone on recovery reload.
                    self.expected_counter = 0;
                    self.watchdog_tripped = false;
                }
                Ok(json!({ "reloaded": version }))
            }
            VmAction::ReloadSyntaxError => {
                let res = precompile_sources("svc.ts", &[("svc.ts", SRC_SYNTAX_ERR)]);
                if res.is_ok() {
                    return Err(Failure::assert("syntax-accepted", "syntax error compiled"));
                }
                Ok(json!({ "rejected": "syntax" }))
            }
            VmAction::ReloadRuntimeThrow => {
                let sources = precompile_sources("svc.ts", &[("svc.ts", SRC_RUNTIME_THROW)])
                    .map_err(|e| Failure::assert("precompile", e.message))?;
                let ok = self.vm.reload(sources).is_ok();
                if ok {
                    return Err(Failure::assert(
                        "runtime-throw-accepted",
                        "reload with boot throw succeeded",
                    ));
                }
                Ok(json!({ "rejected": "runtime-throw" }))
            }
            VmAction::ReloadInfiniteLoop => {
                let sources = precompile_sources("svc.ts", &[("svc.ts", SRC_INFINITE_BOOT)])
                    .map_err(|e| Failure::assert("precompile", e.message))?;
                let ok = self.vm.reload(sources).is_ok();
                if ok {
                    return Err(Failure::assert(
                        "infinite-boot-accepted",
                        "reload with infinite loop succeeded",
                    ));
                }
                // Check whether keep-last-good survived or VM died.
                if self.vm.error().is_some() {
                    self.watchdog_tripped = true;
                }
                Ok(json!({ "rejected": "infinite-boot", "vm_err": self.vm.error().is_some() }))
            }
            VmAction::CallInfiniteLoop => {
                let res = self.vm.call_json("spin", &[]);
                if res.is_ok() {
                    return Err(Failure::assert("spin-returned", "while(true) returned Ok"));
                }
                self.watchdog_tripped = true;
                Ok(json!({ "watchdog": true }))
            }
            VmAction::TrimIdle => {
                self.vm.trim_idle();
                Ok(json!({ "trimmed": true }))
            }
        }
    }
}

struct VmHost;

impl Host for VmHost {
    type App = VmApp;
    type Action = VmAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<VmApp, Failure> {
        VmApp::open()
    }

    fn act(&self, app: &mut VmApp, action: VmAction, _ctx: &HostCtx) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &VmApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "expected_counter": app.expected_counter,
            "watchdog_tripped": app.watchdog_tripped,
            "has_error": app.vm.error().is_some(),
        }))
    }
}

pub struct ScriptVmTest;

impl Test for ScriptVmTest {
    type State = ();
    type Action = VmAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "script-vm".to_owned(),
            description: Some(
                "PluginVm hot reload keep-last-good, saveHotState/loadHotState preservation, and watchdog recovery"
                    .to_owned(),
            ),
            max_steps: Some(10),
            bug: None,
            services: None,
            hosts: vec!["vm".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("vm", VmHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<VmAction>> {
        vec![
            Choice::exact(VmAction::Inc).weight(3),
            Choice::exact(VmAction::DeliverClock { tick: 7 }).weight(2),
            Choice::exact(VmAction::ReloadValid { version: 2 }).weight(2),
            Choice::exact(VmAction::ReloadValid { version: 1 }).weight(2),
            Choice::exact(VmAction::ReloadSyntaxError),
            Choice::exact(VmAction::ReloadRuntimeThrow).weight(2),
            Choice::exact(VmAction::ReloadInfiniteLoop),
            Choice::exact(VmAction::CallInfiniteLoop),
            Choice::exact(VmAction::TrimIdle),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: VmAction) -> Result<(), Failure> {
        w.send("vm", action);
        Ok(())
    }
}
