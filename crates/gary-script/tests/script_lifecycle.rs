#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use gary_config::{Palette, Theme};
use gary_script::{HostBinder, PluginVm, PluginVmConfig, precompile_sources};
use gary_types::{CapabilityName, PluginId, PluginKind, SlotKey, Topic, TopicCapability};
use rune::{Cx, El, Env, Runtime, Tx, col};
use rune_psychoscript::Sources;

struct App {
    vm: PluginVm,
}

fn render_app(app: &App, cx: &mut Cx<App>) -> El {
    col().w_full().h_full().child(app.vm.view(cx))
}

#[test]
fn tsx_widget_uses_gary_modules_renders_in_rune_and_preserves_hot_state_on_reload() {
    let plugin = PluginId::parse("user.clock").expect("id");
    let slot = SlotKey::new(plugin, PluginKind::BarWidget);
    let clock_topic = Topic::Capability(TopicCapability::new(CapabilityName::Clock).expect("t"));

    let mut settings = BTreeMap::new();
    settings.insert("format".to_owned(), serde_json::json!("24h"));
    let bridge = HostBinder::new_bridge(&Theme::from_palette(&Palette::default()), settings);
    bridge.set_latest_topic(
        clock_topic.clone(),
        std::sync::Arc::new(rune_psychoscript::Data::from_json(
            &serde_json::json!({ "text": "12:00" }),
        )),
    );

    let mut subs = BTreeSet::new();
    subs.insert(clock_topic.clone());
    let binder = HostBinder {
        slot: slot.clone(),
        allowed_uses: BTreeSet::new(),
        subscribed_topics: subs,
        bridge: bridge.clone(),
        capabilities: None,
    };

    let v1_code = r#"
const theme = require("@gary/theme");
const config = require("@gary/config");
const state = require("@gary/state");
const log = require("@gary/log");

let ticks: number = 0;
let lastTime: string = state.latest("clock")?.text ?? "--:--";

state.signals["clock"].Connect((val: any) => {
  ticks += 1;
  lastTime = val.text;
});

log.info(`booted with format=${config.get("format")} barH=${theme.get().bar.height}`);

export function saveHotState() { return { ticks, lastTime }; }
export function loadHotState(s: any) {
  if (s && typeof s.ticks === "number") ticks = s.ticks;
  if (s && typeof s.lastTime === "string") lastTime = s.lastTime;
}
export function status() {
  return { ticks, lastTime, format: config.get("format"), barH: theme.get().bar.height };
}
export function render(view: any) {
  return (
    <row gap={4}>
      <sf-symbol name="clock" size={14} />
      <divider vertical={true} thickness={1} />
      <text>{lastTime}</text>
    </row>
  );
}
"#;

    let sources = precompile_sources("widget.tsx", &[("widget.tsx", v1_code)]).expect("precompile");
    let vm = PluginVm::start(slot, sources, binder, None, PluginVmConfig::default());
    assert!(vm.error().is_none(), "boot error: {:?}", vm.error());

    assert!(vm.deliver_topic(&clock_topic, &serde_json::json!({ "text": "12:34" })));
    let st = vm.call_json("status", &[]).expect("status");
    assert_eq!(st["ticks"], 1);
    assert_eq!(st["lastTime"], "12:34");
    assert_eq!(st["format"], "24h");
    assert_eq!(st["barH"], 32.0);

    let logs = bridge.snapshot_logs();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].level, "info");
    assert!(logs[0].message.contains("format=24h"));

    // Keep-last-good hot reload with a syntax error keeps v1 alive.
    let bad = Sources::new()
        .with("widget.tsx", "export function render( { BROKEN")
        .entry("widget.tsx");
    assert!(vm.reload(bad).is_err());
    let still_ok = vm.call_json("status", &[]).expect("still alive");
    assert_eq!(still_ok["ticks"], 1);

    // Valid precompiled reload preserves hot state!
    vm.prewarm();
    let v2 = precompile_sources("widget.tsx", &[("widget.tsx", v1_code)]).expect("precompile v2");
    let outcome = vm.reload(v2).expect("reload ok");
    assert!(outcome.hot_state_preserved);
    let after = vm.call_json("status", &[]).expect("after reload");
    assert_eq!(after["ticks"], 1);
    assert_eq!(after["lastTime"], "12:34");

    // Headless Rune runtime renders the TSX widget cleanly.
    let mut rt = Runtime::new(App { vm }, render_app, (1512.0, 38.0), Env::new(true, 2.0));
    let _rendered = rt.frame(0.0);
}

#[test]
fn service_vm_watchdog_kills_infinite_loop_and_recovers_via_psbc_reload() {
    let plugin = PluginId::parse("user.svc").expect("id");
    let slot = SlotKey::new(plugin, PluginKind::Service);
    let bridge = HostBinder::new_bridge(&Theme::from_palette(&Palette::default()), BTreeMap::new());
    let binder = HostBinder {
        slot: slot.clone(),
        allowed_uses: BTreeSet::new(),
        subscribed_topics: BTreeSet::new(),
        bridge,
        capabilities: None,
    };

    let code = r#"
let count = 0;
export function burst(n: number) {
  for (let i = 0; i < n; i++) setTimeout(() => { count += 1; }, 10);
}
export function getCount() { return count; }
export function hang() { while (true) {} }
"#;
    let sources = precompile_sources("svc.ts", &[("svc.ts", code)]).expect("precompile");
    let cfg = PluginVmConfig {
        time_limit: Duration::from_millis(60),
        poll_max_callbacks: 10,
        ..PluginVmConfig::default()
    };
    let vm = PluginVm::start(slot, sources, binder, None, cfg);
    assert!(vm.error().is_none());

    // Cooperative PollBudget yields across frames instead of starving 120 Hz loop.
    assert!(vm.call_json("burst", &[serde_json::json!(45)]).is_ok());
    let mut tx = Tx::default();
    let mut polls = 0usize;
    let mut t = 0.02;
    while vm.poll(t, &mut tx) && polls < 20 {
        polls += 1;
        t += 1.0 / 120.0;
    }
    assert!(
        polls >= 4,
        "expected cooperative multi-frame yield, got {polls}"
    );
    assert_eq!(vm.call_json("getCount", &[]).expect("count"), 45);

    // Runaway infinite loop is stopped by watchdog and recovers cleanly via psbc reload.
    assert!(vm.call_json("hang", &[]).is_err());
    let fresh = precompile_sources("svc.ts", &[("svc.ts", code)]).expect("precompile fresh");
    assert!(vm.reload(fresh).is_ok());
    assert_eq!(vm.call_json("getCount", &[]).expect("recovered"), 0);
}
