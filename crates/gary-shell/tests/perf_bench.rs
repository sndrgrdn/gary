#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant as StdInstant;

use gary_config::GaryPaths;
use gary_core::{Event, Input, Shell};
use gary_protocol::Request;
use gary_script::{HostBinder, PluginVm, PluginVmConfig, precompile_sources};
use gary_shell::{ShellDriver, ShellDriverConfig, builtin_plugins};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    CapabilityName, DisplayId, DisplayInfo, Instant, NotchRange, Pid, Platform, PluginId,
    PluginKind, Rect, SlotKey, SurfaceAddress, Topic, TopicCapability, TopicPayload, WallTime,
};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn temp_paths(tag: &str) -> GaryPaths {
    let n = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("gary-bench-{tag}-{}-{n}", std::process::id()));
    drop(fs::create_dir_all(&root));
    GaryPaths::under_root(&root)
}

#[allow(clippy::expect_used, clippy::disallowed_methods)]
fn time_us<F: FnMut()>(iters: usize, mut f: F) -> (f64, f64) {
    let mut samples = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t0 = StdInstant::now();
        f();
        samples.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
    }
    samples.sort_by(f64::total_cmp);
    let p50 = samples[samples.len() / 2];
    let p95 = samples[(samples.len() * 95) / 100];
    (p50, p95)
}

#[test]
#[ignore = "run explicitly with --release -- --ignored --nocapture"]
#[allow(clippy::expect_used, clippy::disallowed_methods)]
fn bench_shell_hot_paths() {
    // 1. StateHub + Shell::step 200 KB topic publish x 10 subscribers
    let mut shell = Shell::new(Pid::new(1).expect("p"), false);
    let mut catalog = Vec::new();
    let mut enabled = BTreeSet::new();
    for i in 0..10 {
        let id = PluginId::parse(&format!("bench.sub{i}")).expect("id");
        let mf_raw = format!(
            r#"{{"schemaVersion":2,"id":"bench.sub{i}","name":"Sub{i}","kinds":["service"],"entryPoints":{{"service":"s.ts"}},"subscribes":["apps"]}}"#
        );
        let mf = gary_config::PluginManifest::parse_json(&mf_raw, gary_types::PluginOrigin::User)
            .expect("mf");
        catalog.push(mf);
        enabled.insert(id);
    }
    let cfg = gary_config::ShellConfig {
        enabled,
        ..gary_config::ShellConfig::default()
    };
    let theme = gary_config::Theme::from_palette(&gary_config::Palette::default());
    let effects = shell.step(Input {
        now: Instant::from_millis(1),
        wall: WallTime::EPOCH,
        event: Event::Started {
            own_pid: Pid::new(1).expect("p"),
            drives_system: false,
            displays: vec![],
            config: cfg,
            theme,
            catalog,
        },
    });
    for eff in effects {
        if let gary_core::Effect::StartVm { slot, vm, .. } = eff {
            drop(shell.step(Input {
                now: Instant::from_millis(2),
                wall: WallTime::EPOCH,
                event: Event::VmLoaded { slot, vm },
            }));
        }
    }
    let apps_topic = Topic::Capability(TopicCapability::new(CapabilityName::Apps).expect("tc"));
    let big_items: Vec<serde_json::Value> = (0..500)
        .map(|i| {
            serde_json::json!({
                "app": format!("com.example.app{i}"),
                "name": format!("Application Number {i}"),
                "pid": 1000 + i,
                "path": format!("/Applications/ApplicationNumber{i}.app"),
                "active": i == 0,
                "hidden": false,
            })
        })
        .collect();
    let mut tick = 0u64;
    let (hub_p50, hub_p95) = time_us(200, || {
        tick += 1;
        let payload = Arc::new(serde_json::json!({ "seq": tick, "running": big_items }));
        drop(shell.step(Input {
            now: Instant::from_millis(10 + tick),
            wall: WallTime::EPOCH,
            event: Event::TopicPublished {
                topic: apps_topic.clone(),
                value: TopicPayload::Json(payload),
            },
        }));
    });
    let prealloc: Vec<Arc<serde_json::Value>> = (0..200u64)
        .map(|i| Arc::new(serde_json::json!({ "seq": i + 10_000, "running": big_items })))
        .collect();
    let mut pre_idx = 0usize;
    let (hub_dispatch_p50, hub_dispatch_p95) = time_us(200, || {
        let payload = Arc::clone(&prealloc[pre_idx]);
        pre_idx += 1;
        drop(shell.step(Input {
            now: Instant::from_millis(500 + pre_idx as u64),
            wall: WallTime::EPOCH,
            event: Event::TopicPublished {
                topic: apps_topic.clone(),
                value: TopicPayload::Json(payload),
            },
        }));
    });

    // 2. Builtin cold TSX compile + VM start vs precompiled Sources start
    let clock_bp = builtin_plugins()
        .into_iter()
        .find(|b| b.manifest.id.as_str() == "gary.clock")
        .expect("clock");
    let slot = SlotKey::new(clock_bp.manifest.id.clone(), PluginKind::BarWidget);
    let bridge = HostBinder::new_bridge(
        &gary_config::Theme::from_palette(&gary_config::Palette::default()),
        BTreeMap::new(),
    );

    let (cold_compile_p50, cold_compile_p95) = time_us(30, || {
        let src = precompile_sources(
            clock_bp.entry_file,
            &[(clock_bp.entry_file, clock_bp.source)],
        )
        .expect("precompile");
        let binder = HostBinder {
            slot: slot.clone(),
            allowed_uses: BTreeSet::new(),
            subscribed_topics: [Topic::Capability(
                TopicCapability::new(CapabilityName::Clock).expect("c"),
            )]
            .into_iter()
            .collect(),
            bridge: Arc::clone(&bridge),
            capabilities: None,
        };
        let vm = PluginVm::start(slot.clone(), src, binder, None, PluginVmConfig::default());
        assert!(vm.error().is_none());
    });

    let precompiled = precompile_sources(
        clock_bp.entry_file,
        &[(clock_bp.entry_file, clock_bp.source)],
    )
    .expect("precompile");
    let (psbc_start_p50, psbc_start_p95) = time_us(30, || {
        let binder = HostBinder {
            slot: slot.clone(),
            allowed_uses: BTreeSet::new(),
            subscribed_topics: [Topic::Capability(
                TopicCapability::new(CapabilityName::Clock).expect("c"),
            )]
            .into_iter()
            .collect(),
            bridge: Arc::clone(&bridge),
            capabilities: None,
        };
        let vm = PluginVm::start(
            slot.clone(),
            precompiled.clone(),
            binder,
            None,
            PluginVmConfig::default(),
        );
        assert!(vm.error().is_none());
    });

    // 3. Full ShellDriver boot + IPC + feed tick
    let paths = temp_paths("driver");
    drop(fs::create_dir_all(&paths.config_dir));
    fs::write(
        paths.shell_config(),
        r#"{"enabled":["gary.clock","gary.battery"],"bar":{"right":["gary.battery","gary.clock"]}}"#,
    )
    .expect("write");
    let disp = vec![DisplayInfo {
        id: DisplayId::parse("cg-1").expect("id"),
        index: 0,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: Some(NotchRange::new(656.0, 856.0).expect("n")),
        refresh_rate: 120,
    }];
    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = fake;

    let (boot_p50, boot_p95) = time_us(15, || {
        let _drv = ShellDriver::boot(ShellDriverConfig {
            platform: Arc::clone(&platform),
            drives_system: false,
            paths: paths.clone(),
            own_pid: Pid::new(42).expect("p"),
            displays: disp.clone(),
        })
        .expect("boot");
    });

    let mut drv = ShellDriver::boot(ShellDriverConfig {
        platform: Arc::clone(&platform),
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(42).expect("p"),
        displays: disp,
    })
    .expect("boot");
    let ping_line = Request::Ping.encode_line().expect("enc");
    let tree_line = Request::Tree {
        target: SurfaceAddress::parse("builtin.bar:main").expect("a"),
    }
    .encode_line()
    .expect("enc");
    let (ipc_ping_p50, ipc_ping_p95) = time_us(1000, || {
        let _ = drv.handle_ipc_line(Instant::from_millis(100), WallTime::EPOCH, &ping_line);
    });
    let (ipc_tree_p50, ipc_tree_p95) = time_us(500, || {
        let _ = drv.handle_ipc_line(Instant::from_millis(100), WallTime::EPOCH, &tree_line);
    });
    let mut t_ms = 1_000u64;
    let (feed_idle_p50, feed_idle_p95) = time_us(2000, || {
        t_ms += 100;
        let _ = drv.tick_feeds(Instant::from_millis(t_ms), WallTime::EPOCH);
    });

    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "state_hub_200kb_10subs_us": { "p50": hub_p50, "p95": hub_p95 },
            "state_hub_200kb_10subs_dispatch_only_us": { "p50": hub_dispatch_p50, "p95": hub_dispatch_p95 },
            "vm_cold_tsx_start_us": { "p50": cold_compile_p50, "p95": cold_compile_p95 },
            "vm_psbc_start_us": { "p50": psbc_start_p50, "p95": psbc_start_p95 },
            "driver_boot_us": { "p50": boot_p50, "p95": boot_p95 },
            "ipc_ping_us": { "p50": ipc_ping_p50, "p95": ipc_ping_p95 },
            "ipc_tree_us": { "p50": ipc_tree_p50, "p95": ipc_tree_p95 },
            "feed_tick_us": { "p50": feed_idle_p50, "p95": feed_idle_p95 },
        }))
        .unwrap_or_default()
    );
    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}
