#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::disallowed_methods)]

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant as StdInstant;

use gary_config::GaryPaths;
use gary_core::{Event, Input, Shell};
use gary_plugin_sdk::{
    CapabilityName, Effect, GaryPlugin, Icon, Input as PluginInput, InvariantViolation, Label,
    MenuBarItem, Never, PluginPresence, Runtime, Surface, Topics, Ui, manifest_for,
};
use gary_protocol::Request;
use gary_shell::{BuiltinPlugin, ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    CapabilityName as Cap, DisplayId, DisplayInfo, Instant, NotchRange, Pid, Platform, Rect,
    SurfaceAddress, Topic, TopicCapability, TopicPayload, WallTime,
};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn temp_paths(label: &str) -> GaryPaths {
    let n = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("gary-bench-{label}-{}-{n}", std::process::id()));
    drop(fs::create_dir_all(&root));
    GaryPaths::under_root(&root)
}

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

struct BenchClock;

impl GaryPlugin for BenchClock {
    type State = String;
    type Event = ();
    type Timer = Never;

    const ID: &'static str = "bench.clock";
    const NAME: &'static str = "Bench Clock";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [TopicCapability] =
        &[TopicCapability::try_new(CapabilityName::Clock).expect("clock")];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        ("--:--".to_owned(), Vec::new())
    }

    fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
        Ok(())
    }

    fn step(
        state: Self::State,
        input: PluginInput<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        let next = match input {
            PluginInput::Topic(TopicPayload::Clock(snap)) => snap.text.to_string(),
            _ => state,
        };
        (next, Vec::new())
    }

    fn render(state: &Self::State, surface: Surface, _topics: &Topics, ui: &mut Ui<Self::Event>) {
        if surface == Surface::MenuBarItem {
            ui.menu_bar_item(MenuBarItem::new("Clock"), |ui| {
                ui.symbol(gary_plugin_sdk::Symbol::new(Icon::Clock).size(13.0));
                ui.label(Label::new(state));
            });
        }
    }
}

fn bench_clock_builtin() -> BuiltinPlugin {
    BuiltinPlugin {
        manifest: manifest_for::<BenchClock>().expect("manifest"),
        instantiate: || Ok(Box::new(Runtime::<BenchClock>::new_slot()?)),
    }
}

#[test]
#[ignore = "run explicitly with --release -- --ignored --nocapture"]
fn bench_shell_hot_paths() {
    let mut shell = Shell::new(Pid::new(1).expect("p"), false);
    let mut catalog = Vec::new();
    let mut enabled = std::collections::BTreeSet::new();
    for i in 0..10 {
        let id = gary_types::PluginId::parse(&format!("bench.sub{i}")).expect("id");
        let mf = gary_config::PluginManifest::builtin(
            id.clone(),
            format!("Sub{i}"),
            [gary_types::PluginKind::Service].into_iter().collect(),
            std::collections::BTreeMap::new(),
            [(
                gary_types::PluginKind::Service,
                [Topic::Capability(
                    TopicCapability::new(Cap::Apps).expect("apps"),
                )]
                .into_iter()
                .collect(),
            )]
            .into_iter()
            .collect(),
            std::collections::BTreeMap::new(),
            std::collections::BTreeSet::new(),
        )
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
    let apps_topic = Topic::Capability(TopicCapability::new(Cap::Apps).expect("tc"));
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

    let (native_slot_p50, native_slot_p95) = time_us(1000, || {
        let slot = Runtime::<BenchClock>::new_slot().expect("slot");
        let _ = std::hint::black_box(slot);
    });

    let paths = temp_paths("driver");
    drop(fs::create_dir_all(&paths.config_dir));
    fs::write(
        paths.shell_config(),
        r#"{"enabled":["bench.clock"],"bar":{"right":["bench.clock"]}}"#,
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

    let (boot_p50, boot_p95) = time_us(50, || {
        let _drv = ShellDriver::boot(ShellDriverConfig {
            platform: Arc::clone(&platform),
            drives_system: false,
            paths: paths.clone(),
            own_pid: Pid::new(42).expect("p"),
            displays: disp.clone(),
            extra_builtins: vec![bench_clock_builtin()],
        })
        .expect("boot");
    });

    let mut drv = ShellDriver::boot(ShellDriverConfig {
        platform: Arc::clone(&platform),
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(42).expect("p"),
        displays: disp,
        extra_builtins: vec![bench_clock_builtin()],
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
            "native_slot_boot_us": { "p50": native_slot_p50, "p95": native_slot_p95 },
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
