#![forbid(unsafe_code)]
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used
)]

//! Permanent hermetic local hot-path benchmark & allocation harness for Gary.
//!
//! Run in release mode:
//!   `cargo bench --offline -p gary --bench hot_paths -- --out tmp/perf-baseline/baseline.json`
//!
//! Measures p50/p95/p99 latency (ns), exact heap allocations (count + bytes per op), and peak RSS
//! across `gary-core`, `gary-script`, `gary-caps`, `gary-shell`, `gary-protocol`, and `gary-socket`
//! with zero macOS desk-state side effects and zero VM dependency.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::hint::black_box;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant as StdInstant};

use gary_caps::CapabilityRegistry;
use gary_config::{GaryPaths, Palette, PluginManifest, ShellConfig, Theme};
use gary_core::{Effect, Event, Input, Shell};
use gary_macos::bench_alloc::{self, CountingAlloc};
use gary_protocol::{LineBuffer, MAX_MESSAGE_BYTES, Request, Response};
use gary_script::{HostBinder, HostBridge, PluginVm, PluginVmConfig, precompile_sources};
use gary_shell::{PluginCheckOptions, ShellDriver, ShellDriverConfig, check_plugin_dir};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    CapabilityName, DisplayId, DisplayInfo, Instant, NotchRange, Pid, PluginId, PluginKind,
    PluginOrigin, Rect, SlotKey, SurfaceAddress, SurfaceLayer, Topic, TopicCapability,
    TopicPayload, WallTime,
};
use rune::{Env, Runtime};
use rune_psychoscript::{Data, Sources};

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc;

#[derive(Debug, Clone)]
struct BenchResult {
    name: &'static str,
    iters: usize,
    p50_ns: u64,
    p95_ns: u64,
    p99_ns: u64,
    mean_ns: f64,
    allocs_per_op: f64,
    bytes_per_op: f64,
}

fn measure<F: FnMut()>(name: &'static str, warmup: usize, iters: usize, mut f: F) -> BenchResult {
    for _ in 0..warmup {
        f();
    }
    let mut samples = Vec::with_capacity(iters);
    let alloc_before = bench_alloc::snapshot();
    for _ in 0..iters {
        let t0 = StdInstant::now();
        f();
        samples.push(t0.elapsed().as_nanos() as u64);
    }
    let alloc_delta = bench_alloc::snapshot().delta_since(alloc_before);
    samples.sort_unstable();
    let pct = |p: usize| -> u64 {
        let idx = ((samples.len() - 1) * p) / 100;
        samples[idx]
    };
    let sum: u128 = samples.iter().map(|&x| u128::from(x)).sum();
    BenchResult {
        name,
        iters,
        p50_ns: pct(50),
        p95_ns: pct(95),
        p99_ns: pct(99),
        mean_ns: (sum as f64) / (iters as f64),
        allocs_per_op: (alloc_delta.alloc_count as f64) / (iters as f64),
        bytes_per_op: (alloc_delta.alloc_bytes as f64) / (iters as f64),
    }
}

fn sample_displays() -> Vec<DisplayInfo> {
    vec![DisplayInfo {
        id: DisplayId::parse("display-1").unwrap(),
        index: 0,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: Some(NotchRange {
            left: 656.0,
            right: 856.0,
        }),
        refresh_rate: 120,
    }]
}

fn make_temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gary-bench-{tag}-{}", std::process::id()));
    drop(fs::remove_dir_all(&dir));
    fs::create_dir_all(dir.join("config").join("plugins")).unwrap();
    dir
}

const WIDGET_TSX: &str = r#"
const state = require("@gary/state");
const theme = require("@gary/theme");

let text: string = state.latest("clock")?.formatted ?? "12:00";
if (state.signals && state.signals["clock"]) {
  state.signals["clock"].Connect((v: any) => {
    if (v && typeof v.formatted === "string") text = v.formatted;
  });
}

export function saveHotState() {
  return { text };
}

export function loadHotState(s: any) {
  if (s && typeof s.text === "string") text = s.text;
}

export function render() {
  const t = theme.tokens();
  return (
    <row key="w.root" align="center" gap={4}>
      <text key="w.label" size={12} color={t.fg}>{text}</text>
    </row>
  );
}
"#;

const BRIDGE_JS: &str = r#"
const audio = require("@gary/audio");
const apps = require("@gary/apps");
const storage = require("@gary/storage");
const state = require("@gary/state");

export function benchAudio() {
  return audio.snapshot();
}

export function benchApps() {
  return apps.running();
}

export function benchStorageRoundtrip() {
  storage.set("k", { n: 42 });
  return storage.get("k");
}

export function benchStateLatest() {
  return state.latest("clock");
}

export function render() {
  return <text>bridge</text>;
}
"#;

const SERVICE_JS: &str = r#"
const state = require("@gary/state");
let count = 0;
if (state.signals && state.signals["clock"]) {
  state.signals["clock"].Connect(() => { count += 1; });
}
export function ping() { return count; }
"#;

fn bench_core() -> Vec<BenchResult> {
    let mut results = Vec::new();
    let own_pid = Pid::new(100).unwrap();
    let mut shell = Shell::new(own_pid, false);
    let mut catalog = Vec::new();
    let mut enabled = BTreeSet::new();
    for i in 0..8 {
        let id_str = format!("bench.w{i}");
        let id = PluginId::parse(&id_str).unwrap();
        enabled.insert(id);
        let raw = serde_json::json!({
            "schemaVersion": 2,
            "id": id_str,
            "name": id_str,
            "kinds": ["bar-widget"],
            "entryPoints": { "bar-widget": "bar.tsx" },
            "subscribes": ["clock"]
        })
        .to_string();
        catalog.push(PluginManifest::parse_json(&raw, PluginOrigin::User).unwrap());
    }
    let config = ShellConfig {
        enabled,
        ..ShellConfig::default()
    };
    let theme = Theme::from_palette(&Palette::default());
    let start_effects = shell.step(Input {
        now: Instant::from_millis(1),
        wall: WallTime::EPOCH,
        event: Event::Started {
            own_pid,
            drives_system: false,
            displays: sample_displays(),
            config,
            theme,
            catalog,
        },
    });
    for eff in start_effects {
        if let Effect::StartVm { slot, vm, .. } = eff {
            drop(shell.step(Input {
                now: Instant::from_millis(2),
                wall: WallTime::EPOCH,
                event: Event::VmLoaded { slot, vm },
            }));
        }
    }

    let mut tick = 10u64;
    results.push(measure(
        "core/shell_step_frame_recorded",
        500,
        10_000,
        || {
            tick += 1;
            let effs = shell.step(Input {
                now: Instant::from_millis(tick),
                wall: WallTime::EPOCH,
                event: Event::FrameRecorded {
                    duration_ns: 120_000,
                },
            });
            black_box(effs);
        },
    ));

    let clock_topic = Topic::Capability(TopicCapability::new(CapabilityName::Clock).unwrap());
    let fixed_val = Arc::new(serde_json::json!({ "unix": 1000, "formatted": "12:00" }));
    drop(shell.step(Input {
        now: Instant::from_millis(tick),
        wall: WallTime::EPOCH,
        event: Event::TopicPublished {
            topic: clock_topic.clone(),
            value: TopicPayload::Json(Arc::clone(&fixed_val)),
        },
    }));

    results.push(measure(
        "core/shell_step_topic_dedup_hit",
        500,
        10_000,
        || {
            tick += 1;
            let effs = shell.step(Input {
                now: Instant::from_millis(tick),
                wall: WallTime::EPOCH,
                event: Event::TopicPublished {
                    topic: clock_topic.clone(),
                    value: TopicPayload::Json(Arc::clone(&fixed_val)),
                },
            });
            black_box(effs);
        },
    ));

    let mut seq = 0u64;
    results.push(measure(
        "core/shell_step_topic_fanout_8",
        500,
        10_000,
        || {
            seq += 1;
            tick += 1;
            let val = Arc::new(serde_json::json!({ "unix": seq, "formatted": "12:01" }));
            let effs = shell.step(Input {
                now: Instant::from_millis(tick),
                wall: WallTime::EPOCH,
                event: Event::TopicPublished {
                    topic: clock_topic.clone(),
                    value: TopicPayload::Json(val),
                },
            });
            black_box(effs);
        },
    ));

    let addr = SurfaceAddress::parse("bench.w0:main").unwrap();
    results.push(measure(
        "core/shell_step_surface_show_hide",
        200,
        5_000,
        || {
            tick += 1;
            let e1 = shell.step(Input {
                now: Instant::from_millis(tick),
                wall: WallTime::EPOCH,
                event: Event::ShowSurface {
                    address: addr.clone(),
                    origin: Some(Rect::new(100.0, 40.0, 240.0, 180.0)),
                    layer: SurfaceLayer::Overlay,
                    focusable: true,
                },
            });
            tick += 1;
            let e2 = shell.step(Input {
                now: Instant::from_millis(tick),
                wall: WallTime::EPOCH,
                event: Event::HideSurface {
                    address: addr.clone(),
                },
            });
            black_box((e1, e2));
        },
    ));

    results
}

fn bench_script_and_caps() -> Vec<BenchResult> {
    let mut results = Vec::new();
    let root = make_temp_root("script");
    let platform = Arc::new(FakePlatform::default());
    let caps = Arc::new(CapabilityRegistry::new(
        Arc::clone(&platform) as Arc<dyn gary_types::Platform>,
        root.join("config"),
    ));
    let theme = Theme::from_palette(&Palette::default());
    let bridge = HostBridge::new_with_storage(&theme, BTreeMap::new(), Some(root.join("storage")));
    let clock_topic = Topic::Capability(TopicCapability::new(CapabilityName::Clock).unwrap());
    bridge.set_latest_topic(
        clock_topic.clone(),
        Arc::new(Data::from_json(
            &serde_json::json!({"unix": 1, "formatted": "12:00"}),
        )),
    );
    let mut sub_clock = BTreeSet::new();
    sub_clock.insert(clock_topic.clone());

    results.push(measure("script/precompile_widget_tsx", 20, 200, || {
        let compiled = precompile_sources("bar.tsx", &[("bar.tsx", WIDGET_TSX)]).unwrap();
        black_box(compiled);
    }));

    let widget_psbc = precompile_sources("bar.tsx", &[("bar.tsx", WIDGET_TSX)]).unwrap();
    let service_psbc = precompile_sources("svc.js", &[("svc.js", SERVICE_JS)]).unwrap();

    results.push(measure("script/vm_boot_15_precompiled", 2, 10, || {
        let mut vms = Vec::with_capacity(15);
        for i in 0..15 {
            let (kind, src) = if i < 8 {
                (PluginKind::BarWidget, widget_psbc.clone())
            } else if i < 12 {
                (PluginKind::Overlay, widget_psbc.clone())
            } else {
                (PluginKind::Service, service_psbc.clone())
            };
            let slot = SlotKey::new(PluginId::parse(&format!("bench.p{i}")).unwrap(), kind);
            let binder = HostBinder {
                slot: slot.clone(),
                allowed_uses: BTreeSet::new(),
                subscribed_topics: sub_clock.clone(),
                bridge: bridge.clone(),
                capabilities: None,
            };
            vms.push(PluginVm::start(
                slot,
                src,
                binder,
                None,
                PluginVmConfig::default(),
            ));
        }
        black_box(vms);
    }));

    let reload_slot = SlotKey::new(
        PluginId::parse("bench.reload").unwrap(),
        PluginKind::BarWidget,
    );
    let reload_vm = PluginVm::start(
        reload_slot.clone(),
        widget_psbc.clone(),
        HostBinder {
            slot: reload_slot,
            allowed_uses: BTreeSet::new(),
            subscribed_topics: sub_clock.clone(),
            bridge: bridge.clone(),
            capabilities: None,
        },
        None,
        PluginVmConfig::default(),
    );
    results.push(measure("script/vm_reload_prewarmed", 3, 25, || {
        reload_vm.prewarm();
        let outcome = reload_vm.reload(widget_psbc.clone()).unwrap();
        black_box(outcome);
    }));

    let mut tx = rune::Tx::default();
    let mut now_s = 1.0f64;
    results.push(measure("script/vm_poll_idle", 200, 5_000, || {
        now_s += 0.008;
        let dirty = reload_vm.poll(now_s, &mut tx);
        black_box(dirty);
    }));

    let topic_data = Data::from_json(&serde_json::json!({"unix": 42, "formatted": "12:34"}));
    results.push(measure(
        "script/vm_deliver_topic_and_poll",
        100,
        2_000,
        || {
            now_s += 0.008;
            let fired = reload_vm.deliver_topic_data(&clock_topic, &topic_data);
            let dirty = reload_vm.poll(now_s, &mut tx);
            black_box((fired, dirty));
        },
    ));

    // Unsubscribed/no-listener delivery with 50-item payload
    let apps_topic = Topic::Capability(TopicCapability::new(CapabilityName::Apps).unwrap());
    let big_items: Vec<serde_json::Value> = (0..50)
        .map(|i| serde_json::json!({ "pid": 1000 + i, "name": format!("App {i}"), "bundleId": format!("com.example.app{i}"), "active": i == 0 }))
        .collect();
    let big_data = Data::from_json(&serde_json::json!({ "apps": big_items }));
    results.push(measure(
        "script/vm_deliver_topic_no_listener",
        200,
        5_000,
        || {
            let fired = reload_vm.deliver_topic_data(&apps_topic, &big_data);
            black_box(fired);
        },
    ));

    let bridge_slot = SlotKey::new(
        PluginId::parse("bench.bridge").unwrap(),
        PluginKind::BarWidget,
    );
    let bridge_src = Sources::new()
        .with("bridge.tsx", BRIDGE_JS)
        .entry("bridge.tsx");
    let mut allowed_uses = BTreeSet::new();
    allowed_uses.insert(CapabilityName::Audio);
    allowed_uses.insert(CapabilityName::Apps);
    let binder = HostBinder {
        slot: bridge_slot.clone(),
        allowed_uses,
        subscribed_topics: sub_clock,
        bridge: bridge.clone(),
        capabilities: Some(Arc::clone(&caps) as Arc<dyn gary_script::CapabilityBinder>),
    };
    let bridge_vm = PluginVm::start(
        bridge_slot,
        bridge_src,
        binder,
        None,
        PluginVmConfig::default(),
    );

    results.push(measure("caps/bridge_audio_snapshot", 100, 2_000, || {
        let v = bridge_vm.call_json("benchAudio", &[]).unwrap();
        black_box(v);
    }));

    results.push(measure("caps/bridge_apps_list", 100, 2_000, || {
        let v = bridge_vm.call_json("benchApps", &[]).unwrap();
        black_box(v);
    }));

    results.push(measure("caps/bridge_state_latest", 100, 2_000, || {
        let v = bridge_vm.call_json("benchStateLatest", &[]).unwrap();
        black_box(v);
    }));

    results.push(measure("caps/bridge_storage_set_get", 20, 200, || {
        let v = bridge_vm.call_json("benchStorageRoundtrip", &[]).unwrap();
        black_box(v);
    }));

    drop(fs::remove_dir_all(&root));
    results
}

fn bench_shell_driver() -> Vec<BenchResult> {
    let mut results = Vec::new();
    let root = make_temp_root("driver");
    let paths = GaryPaths::under_root(&root);
    let platform = Arc::new(FakePlatform::default());

    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform: Arc::clone(&platform) as Arc<dyn gary_types::Platform>,
        drives_system: false,
        paths,
        own_pid: Pid::new(200).unwrap(),
        displays: sample_displays(),
    })
    .unwrap();

    let clock_topic = Topic::Capability(TopicCapability::new(CapabilityName::Clock).unwrap());
    let fixed_val = Arc::new(serde_json::json!({ "unix": 1000, "formatted": "12:00" }));
    driver.dispatch(
        Instant::from_millis(10),
        WallTime::EPOCH,
        Event::TopicPublished {
            topic: clock_topic.clone(),
            value: TopicPayload::Json(Arc::clone(&fixed_val)),
        },
    );

    let mut t_ms = 20u64;
    results.push(measure(
        "shell/driver_dispatch_topic_dedup_hit",
        200,
        5_000,
        || {
            t_ms += 1;
            driver.dispatch(
                Instant::from_millis(t_ms),
                WallTime::EPOCH,
                Event::TopicPublished {
                    topic: clock_topic.clone(),
                    value: TopicPayload::Json(Arc::clone(&fixed_val)),
                },
            );
        },
    ));

    let mut seq = 0u64;
    results.push(measure(
        "shell/driver_dispatch_topic_changed",
        100,
        2_000,
        || {
            seq += 1;
            t_ms += 1;
            let val = Arc::new(serde_json::json!({
                "unix": seq,
                "formatted": format!("12:{:02}", seq % 60),
            }));
            driver.dispatch(
                Instant::from_millis(t_ms),
                WallTime::EPOCH,
                Event::TopicPublished {
                    topic: clock_topic.clone(),
                    value: TopicPayload::Json(val),
                },
            );
        },
    ));

    results.push(measure(
        "shell/driver_dispatch_frame_recorded",
        200,
        5_000,
        || {
            t_ms += 1;
            driver.dispatch(
                Instant::from_millis(t_ms),
                WallTime::EPOCH,
                Event::FrameRecorded {
                    duration_ns: 100_000,
                },
            );
        },
    ));

    let fixed_now = Instant::from_millis(t_ms);
    let _ = driver.tick_feeds(fixed_now, WallTime::EPOCH);
    results.push(measure("shell/driver_tick_feeds_idle", 200, 5_000, || {
        let n = driver.tick_feeds(fixed_now, WallTime::EPOCH);
        black_box(n);
    }));

    let mut feed_ms = t_ms + 10_000;
    results.push(measure(
        "shell/driver_tick_feeds_due_unchanged",
        100,
        1_000,
        || {
            feed_ms += 5_000;
            let n = driver.tick_feeds(
                Instant::from_millis(feed_ms),
                WallTime::from_micros((feed_ms as i64) * 1000),
            );
            black_box(n);
        },
    ));

    let mut tx = rune::Tx::default();
    let mut now_s = 1.0;
    results.push(measure("shell/driver_poll_vms_idle", 200, 5_000, || {
        now_s += 0.008;
        let dirty = driver.poll_vms(now_s, &mut tx);
        black_box(dirty);
    }));

    // Headless Rune bar frame reusing Runtime vs fresh frame
    let mut persistent_rt = Runtime::new(
        (),
        |(), _cx| rune::el(),
        (1512.0, 38.0),
        Env::new(true, 2.0),
    );
    let _ = persistent_rt.frame(0.0);
    results.push(measure("shell/rune_empty_frame_reuse", 200, 5_000, || {
        let _ = persistent_rt.frame(0.0);
        black_box(persistent_rt.elements().len());
    }));

    // Headless plugin check (layout only vs PNG rasterize)
    let plugin_dir = root.join("config").join("plugins").join("bench-widget");
    fs::create_dir_all(&plugin_dir).unwrap();
    fs::write(
        plugin_dir.join("manifest.json"),
        serde_json::json!({
            "schemaVersion": 2,
            "id": "bench.widget",
            "name": "Bench Widget",
            "kinds": ["bar-widget"],
            "entryPoints": { "bar-widget": "bar.tsx" }
        })
        .to_string(),
    )
    .unwrap();
    fs::write(plugin_dir.join("bar.tsx"), WIDGET_TSX).unwrap();

    let opts_layout = PluginCheckOptions {
        typecheck: false,
        tree: true,
        png: None,
        size: Some((300.0, 38.0)),
        symbols: None,
    };
    results.push(measure("shell/headless_plugin_check_layout", 3, 25, || {
        let rep = check_plugin_dir(&plugin_dir, &opts_layout);
        black_box(rep);
    }));

    let png_out = root.join("bench-out.png");
    let opts_png = PluginCheckOptions {
        typecheck: false,
        tree: true,
        png: Some(png_out),
        size: Some((300.0, 38.0)),
        symbols: None,
    };
    results.push(measure("shell/headless_plugin_check_png", 2, 12, || {
        let rep = check_plugin_dir(&plugin_dir, &opts_png);
        black_box(rep);
    }));

    let stats_line = Request::Stats.encode_line().unwrap();
    results.push(measure("shell/driver_handle_ipc_stats", 100, 2_000, || {
        t_ms += 1;
        let out = driver.handle_ipc_line(Instant::from_millis(t_ms), WallTime::EPOCH, &stats_line);
        black_box(out);
    }));

    let tree_line = Request::Tree {
        target: SurfaceAddress::parse("gary.bar").unwrap(),
    }
    .encode_line()
    .unwrap();
    results.push(measure("shell/driver_handle_ipc_tree_bar", 5, 30, || {
        t_ms += 1;
        let out = driver.handle_ipc_line(Instant::from_millis(t_ms), WallTime::EPOCH, &tree_line);
        black_box(out);
    }));

    // Realistic loaded shell: 8 enabled bar widgets subscribed to 8 topics + 20 manifest hotkeys + 1 overlay
    let loaded_root = make_temp_root("driver-loaded");
    let loaded_paths = GaryPaths::under_root(&loaded_root);
    let topics_8 = [
        "apps",
        "audio",
        "battery",
        "bluetooth",
        "wifi",
        "nowplaying",
        "session",
        "system",
    ];
    let mut enabled_ids = Vec::new();
    for (idx, topic_name) in topics_8.iter().enumerate() {
        let pid = format!("bench.w{idx}");
        enabled_ids.push(pid.clone());
        let pdir = loaded_paths.user_plugins_dir().join(&pid);
        fs::create_dir_all(&pdir).unwrap();
        let mut hotkeys = serde_json::Map::new();
        for h in 0..3 {
            if idx * 3 + h < 20 {
                let key_ch = (b'a' + ((idx * 3 + h) as u8)) as char;
                hotkeys.insert(
                    format!("act{h}"),
                    serde_json::Value::String(format!("hyper+{key_ch}")),
                );
            }
        }
        let manifest = serde_json::json!({
            "schemaVersion": 2,
            "id": pid,
            "name": pid,
            "kinds": ["bar-widget", "overlay"],
            "entryPoints": { "bar-widget": "bar.tsx", "overlay": "overlay.tsx" },
            "subscribes": [topic_name, "clock"],
            "hotkeys": hotkeys,
        });
        fs::write(pdir.join("manifest.json"), manifest.to_string()).unwrap();
        fs::write(pdir.join("bar.tsx"), WIDGET_TSX).unwrap();
        fs::write(pdir.join("overlay.tsx"), WIDGET_TSX).unwrap();
    }
    fs::write(
        loaded_paths.shell_config(),
        serde_json::json!({
            "enabled": enabled_ids,
            "bar": { "left": ["bench.w0", "bench.w1"], "right": ["bench.w2", "bench.w3"] }
        })
        .to_string(),
    )
    .unwrap();

    let mut loaded_driver = ShellDriver::boot(ShellDriverConfig {
        platform: Arc::clone(&platform) as Arc<dyn gary_types::Platform>,
        drives_system: false,
        paths: loaded_paths,
        own_pid: Pid::new(201).unwrap(),
        displays: sample_displays(),
    })
    .unwrap();
    let mut lt_ms = 1000u64;
    let _ = loaded_driver.tick_feeds(
        Instant::from_millis(lt_ms),
        WallTime::from_micros((lt_ms as i64) * 1000),
    );
    results.push(measure(
        "shell/loaded_tick_feeds_due_unchanged_8w",
        50,
        500,
        || {
            lt_ms += 5_000;
            let n = loaded_driver.tick_feeds(
                Instant::from_millis(lt_ms),
                WallTime::from_micros(1_000_000),
            );
            black_box(n);
        },
    ));
    results.push(measure(
        "shell/loaded_dispatch_frame_20hotkeys",
        200,
        5_000,
        || {
            lt_ms += 1;
            loaded_driver.dispatch(
                Instant::from_millis(lt_ms),
                WallTime::EPOCH,
                Event::FrameRecorded {
                    duration_ns: 100_000,
                },
            );
        },
    ));
    let loaded_clock_val = Arc::new(serde_json::json!({"unix": 999, "formatted": "09:59"}));
    loaded_driver.dispatch(
        Instant::from_millis(lt_ms),
        WallTime::EPOCH,
        Event::TopicPublished {
            topic: clock_topic.clone(),
            value: TopicPayload::Json(Arc::clone(&loaded_clock_val)),
        },
    );
    results.push(measure(
        "shell/loaded_dispatch_topic_dedup_20hotkeys",
        200,
        5_000,
        || {
            lt_ms += 1;
            loaded_driver.dispatch(
                Instant::from_millis(lt_ms),
                WallTime::EPOCH,
                Event::TopicPublished {
                    topic: clock_topic.clone(),
                    value: TopicPayload::Json(Arc::clone(&loaded_clock_val)),
                },
            );
        },
    ));
    let mut lseq = 0u64;
    let topic_list = [
        Topic::Capability(TopicCapability::new(CapabilityName::Clock).unwrap()),
        Topic::Capability(TopicCapability::new(CapabilityName::Audio).unwrap()),
        Topic::Capability(TopicCapability::new(CapabilityName::Battery).unwrap()),
        Topic::Capability(TopicCapability::new(CapabilityName::System).unwrap()),
    ];
    results.push(measure("shell/loaded_multi_topic_tick_8w", 50, 500, || {
        lseq += 1;
        lt_ms += 1;
        for t in &topic_list {
            loaded_driver.dispatch(
                Instant::from_millis(lt_ms),
                WallTime::EPOCH,
                Event::TopicPublished {
                    topic: t.clone(),
                    value: TopicPayload::Json(Arc::new(
                        serde_json::json!({ "seq": lseq, "formatted": "12:00" }),
                    )),
                },
            );
        }
    }));
    let mount_addr = SurfaceAddress::parse("bench.w0:main").unwrap();
    results.push(measure("shell/loaded_mount_measure_surface", 3, 25, || {
        lt_ms += 1;
        loaded_driver.dispatch(
            Instant::from_millis(lt_ms),
            WallTime::EPOCH,
            Event::ShowSurface {
                address: mount_addr.clone(),
                origin: Some(Rect::new(40.0, 38.0, 200.0, 120.0)),
                layer: SurfaceLayer::Overlay,
                focusable: true,
            },
        );
        lt_ms += 1;
        loaded_driver.dispatch(
            Instant::from_millis(lt_ms),
            WallTime::EPOCH,
            Event::HideSurface {
                address: mount_addr.clone(),
            },
        );
    }));
    drop(fs::remove_dir_all(&loaded_root));

    drop(fs::remove_dir_all(&root));
    results
}

fn bench_protocol_and_socket() -> Vec<BenchResult> {
    let mut results = Vec::new();
    let req = Request::Summon {
        target: SurfaceAddress::parse("gary.clock:popover").unwrap(),
    };
    let line = req.encode_line().unwrap();
    let line_bytes = format!("{line}\n").into_bytes();
    let resp = Response::ok_text("shown");

    results.push(measure(
        "protocol/line_buffer_decode_encode",
        500,
        10_000,
        || {
            let mut buf = LineBuffer::new(MAX_MESSAGE_BYTES);
            let lines = buf.push(&line_bytes);
            let raw = lines.into_iter().next().unwrap().unwrap();
            let decoded = Request::decode_line(&raw).unwrap();
            let encoded = resp.encode_line().unwrap();
            black_box((decoded, encoded));
        },
    ));

    let root = make_temp_root("sock");
    let sock_path = root.join("bench.sock");
    let server = gary_socket::Server::start_exclusive(
        gary_socket::ServerConfig::new(sock_path.clone()),
        |_line: &str| r#"{"status":"ok","text":"pong"}"#.to_owned(),
    )
    .unwrap();
    let ping_line = Request::Ping.encode_line().unwrap();
    results.push(measure("socket/unix_roundtrip", 20, 500, || {
        let reply = gary_socket::request_line(
            &sock_path,
            &ping_line,
            MAX_MESSAGE_BYTES,
            Duration::from_secs(2),
        )
        .unwrap();
        black_box(reply);
    }));
    drop(server);
    drop(fs::remove_dir_all(&root));
    results
}

fn main() {
    let mut out_path: Option<PathBuf> = None;
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--out" && i + 1 < args.len() {
            out_path = Some(PathBuf::from(&args[i + 1]));
            i += 2;
        } else {
            i += 1;
        }
    }

    let mut all = Vec::new();
    all.extend(bench_core());
    all.extend(bench_script_and_caps());
    all.extend(bench_shell_driver());
    all.extend(bench_protocol_and_socket());

    let peak_rss = bench_alloc::peak_rss_bytes();
    println!(
        "{:<42} {:>10} {:>10} {:>10} {:>10} {:>11}",
        "benchmark", "p50 (us)", "p95 (us)", "p99 (us)", "allocs/op", "bytes/op"
    );
    println!("{}", "-".repeat(98));
    for r in &all {
        println!(
            "{:<42} {:>10.2} {:>10.2} {:>10.2} {:>10.1} {:>11.0}",
            r.name,
            r.p50_ns as f64 / 1000.0,
            r.p95_ns as f64 / 1000.0,
            r.p99_ns as f64 / 1000.0,
            r.allocs_per_op,
            r.bytes_per_op,
        );
    }
    println!("\npeak_rss_mib: {:.2}", peak_rss as f64 / (1024.0 * 1024.0));

    if let Some(path) = out_path {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let json = serde_json::json!({
            "peak_rss_bytes": peak_rss,
            "benchmarks": all.iter().map(|r| serde_json::json!({
                "name": r.name,
                "iters": r.iters,
                "p50_ns": r.p50_ns,
                "p95_ns": r.p95_ns,
                "p99_ns": r.p99_ns,
                "mean_ns": r.mean_ns,
                "allocs_per_op": r.allocs_per_op,
                "bytes_per_op": r.bytes_per_op,
            })).collect::<Vec<_>>(),
        });
        fs::write(&path, serde_json::to_string_pretty(&json).unwrap()).unwrap();
        println!("wrote {}", path.display());
    }
}
