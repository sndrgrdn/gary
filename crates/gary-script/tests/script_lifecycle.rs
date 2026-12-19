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

#[test]
fn storage_module_persists_atomically_shares_across_kinds_and_isolates_plugins() {
    let tmp = std::env::temp_dir().join(format!("gary-storage-test-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&tmp));
    assert!(std::fs::create_dir_all(&tmp).is_ok());

    let plugin_a = PluginId::parse("user.alpha").expect("a");
    let plugin_b = PluginId::parse("user.beta").expect("b");
    let bridge = gary_script::HostBridge::new_with_storage(
        &Theme::from_palette(&Palette::default()),
        BTreeMap::new(),
        Some(tmp.clone()),
    );

    let code = r#"
import * as storage from "@gary/storage";

export function put(k: string, v: any) { storage.set(k, v); }
export function get(k: string) { return storage.get(k) ?? null; }
export function keys() { return storage.keys(); }
export function all() { return storage.getAll(); }
export function del(k: string) { return storage.remove(k); }
export function clear() { storage.clear(); }
"#;
    let src = precompile_sources("svc.ts", &[("svc.ts", code)]).expect("precompile");

    let vm_a_svc = PluginVm::start(
        SlotKey::new(plugin_a.clone(), PluginKind::Service),
        src.clone(),
        HostBinder {
            slot: SlotKey::new(plugin_a.clone(), PluginKind::Service),
            allowed_uses: BTreeSet::new(),
            subscribed_topics: BTreeSet::new(),
            bridge: bridge.clone(),
            capabilities: None,
        },
        None,
        PluginVmConfig::default(),
    );
    assert!(
        vm_a_svc.error().is_none(),
        "boot err: {:?}",
        vm_a_svc.error()
    );
    assert!(
        vm_a_svc
            .call_json(
                "put",
                &[
                    serde_json::json!("quota"),
                    serde_json::json!({ "used": 42 })
                ]
            )
            .is_ok()
    );

    // Another kind of the same plugin sees the persisted value.
    let vm_a_menu = PluginVm::start(
        SlotKey::new(plugin_a.clone(), PluginKind::Menu),
        src.clone(),
        HostBinder {
            slot: SlotKey::new(plugin_a.clone(), PluginKind::Menu),
            allowed_uses: BTreeSet::new(),
            subscribed_topics: BTreeSet::new(),
            bridge: bridge.clone(),
            capabilities: None,
        },
        None,
        PluginVmConfig::default(),
    );
    assert_eq!(
        vm_a_menu
            .call_json("get", &[serde_json::json!("quota")])
            .expect("get"),
        serde_json::json!({ "used": 42 })
    );

    // Different plugin cannot see plugin_a's storage.
    let vm_b = PluginVm::start(
        SlotKey::new(plugin_b.clone(), PluginKind::Service),
        src.clone(),
        HostBinder {
            slot: SlotKey::new(plugin_b, PluginKind::Service),
            allowed_uses: BTreeSet::new(),
            subscribed_topics: BTreeSet::new(),
            bridge: bridge.clone(),
            capabilities: None,
        },
        None,
        PluginVmConfig::default(),
    );
    assert_eq!(
        vm_b.call_json("get", &[serde_json::json!("quota")])
            .expect("get b"),
        serde_json::Value::Null
    );

    // Coalesced writes flush atomically on demand; a fresh bridge then reloads from disk.
    assert_eq!(bridge.flush_storage().expect("flush"), 1);
    assert_eq!(bridge.flush_storage().expect("second flush is clean"), 0);

    // Fresh HostBridge against the same directory reloads persisted JSON from disk.
    let bridge2 = gary_script::HostBridge::new_with_storage(
        &Theme::from_palette(&Palette::default()),
        BTreeMap::new(),
        Some(tmp.clone()),
    );
    let vm_a_restarted = PluginVm::start(
        SlotKey::new(plugin_a, PluginKind::Service),
        src,
        HostBinder {
            slot: SlotKey::new(
                PluginId::parse("user.alpha").expect("a"),
                PluginKind::Service,
            ),
            allowed_uses: BTreeSet::new(),
            subscribed_topics: BTreeSet::new(),
            bridge: bridge2.clone(),
            capabilities: None,
        },
        None,
        PluginVmConfig::default(),
    );
    assert_eq!(
        vm_a_restarted
            .call_json("get", &[serde_json::json!("quota")])
            .expect("restarted get"),
        serde_json::json!({ "used": 42 })
    );
    assert_eq!(
        vm_a_restarted.call_json("keys", &[]).expect("keys"),
        serde_json::json!(["quota"])
    );
    assert_eq!(
        vm_a_restarted
            .call_json("del", &[serde_json::json!("quota")])
            .expect("del"),
        serde_json::json!(true)
    );
    assert_eq!(
        vm_a_restarted
            .call_json("keys", &[])
            .expect("keys after del"),
        serde_json::json!([])
    );
    assert_eq!(bridge2.flush_storage().expect("flush del"), 1);

    drop(std::fs::remove_dir_all(tmp));
}

#[test]
fn invalidate_views_repaints_view_and_popover_surface_and_drain_logs_captures_console() {
    struct SurfaceApp {
        vm: PluginVm,
    }

    fn render_both(app: &SurfaceApp, cx: &mut Cx<SurfaceApp>) -> El {
        col()
            .w_full()
            .h_full()
            .child(app.vm.view(cx))
            .child(app.vm.surface(cx, "popover"))
    }

    fn collect_texts(rt: &Runtime<SurfaceApp>) -> Vec<String> {
        rt.elements()
            .iter()
            .filter_map(|info| info.text.clone())
            .collect()
    }

    let palette = Palette::default();
    let theme_a =
        Theme::parse_json(r##"{ "colors": { "accent": "#112233" } }"##, &palette).expect("theme a");
    let theme_b =
        Theme::parse_json(r##"{ "colors": { "accent": "#cc33ff" } }"##, &palette).expect("theme b");

    let plugin = PluginId::parse("user.theme-probe").expect("id");
    let slot = SlotKey::new(plugin, PluginKind::BarWidget);
    let bridge = HostBinder::new_bridge(&theme_a, BTreeMap::new());
    let binder = HostBinder {
        slot: slot.clone(),
        allowed_uses: BTreeSet::new(),
        subscribed_topics: BTreeSet::new(),
        bridge: bridge.clone(),
        capabilities: None,
    };

    let code = r#"
const theme = require("@gary/theme");

console.log("console-info-msg");
console.warn("console-warn-msg");
console.error("console-error-msg");

export function render(view: any) {
  return <text>{`view:${theme.tokens().accent}`}</text>;
}

export function popover(view: any) {
  return <text>{`popover:${theme.tokens().accent}`}</text>;
}
"#;
    let sources = precompile_sources("widget.tsx", &[("widget.tsx", code)]).expect("precompile");
    let vm = PluginVm::start(slot, sources, binder, None, PluginVmConfig::default());
    assert!(vm.error().is_none(), "boot error: {:?}", vm.error());

    let mut rt = Runtime::new(
        SurfaceApp { vm },
        render_both,
        (400.0, 200.0),
        Env::new(true, 2.0),
    );
    let _ = rt.frame(0.0);
    let before = collect_texts(&rt);
    assert!(
        before.iter().any(|t| t == "view:#112233"),
        "expected view with theme_a accent, got {before:?}"
    );
    assert!(
        before.iter().any(|t| t == "popover:#112233"),
        "expected popover with theme_a accent, got {before:?}"
    );

    // Updating the bridge alone leaves Rune's memoized Script trees stale until invalidate_views().
    bridge.set_theme(&theme_b);
    rt.update(|app, _| {
        app.vm.invalidate_views();
    });
    let _ = rt.frame(1.0 / 60.0);
    let after = collect_texts(&rt);
    assert!(
        after.iter().any(|t| t == "view:#cc33ff"),
        "expected view repainted with theme_b accent, got {after:?}"
    );
    assert!(
        after.iter().any(|t| t == "popover:#cc33ff"),
        "expected popover repainted with theme_b accent, got {after:?}"
    );

    // drain_logs captures console messages with mapped levels and clears the ring buffer.
    let drained = bridge.drain_logs();
    assert!(
        drained
            .iter()
            .any(|r| r.level == "info" && r.message.contains("console-info-msg")),
        "missing info console log in {drained:?}"
    );
    assert!(
        drained
            .iter()
            .any(|r| r.level == "warn" && r.message.contains("console-warn-msg")),
        "missing warn console log in {drained:?}"
    );
    assert!(
        drained
            .iter()
            .any(|r| r.level == "error" && r.message.contains("console-error-msg")),
        "missing error console log in {drained:?}"
    );
    assert!(
        bridge.drain_logs().is_empty(),
        "drain_logs must empty queue"
    );
}
