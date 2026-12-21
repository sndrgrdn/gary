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
//! across `gary-core`, `gary-shell`, `gary-protocol`, and `gary-socket` with zero macOS desk-state
//! side effects and zero VM dependency.

use std::collections::BTreeSet;
use std::fs;
use std::hint::black_box;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant as StdInstant};

use gary_config::{GaryPaths, Palette, PluginManifest, ShellConfig, Theme};
use gary_core::{Effect, Event, Input, Shell};
use gary_macos::bench_alloc::{self, CountingAlloc};
use gary_plugin_sdk::{
    Effect as PluginEffect, GaryPlugin, Input as PluginInput, InvariantViolation, Label,
    MenuBarItem, Never, PluginPresence, Runtime as PluginRuntime, Surface, Topics, Ui,
    manifest_for,
};
use gary_protocol::{LineBuffer, MAX_MESSAGE_BYTES, Request, Response};
use gary_shell::{BuiltinPlugin, ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    CapabilityName, DisplayId, DisplayInfo, Instant, NotchRange, Pid, PluginId, PluginOrigin, Rect,
    SurfaceAddress, SurfaceLayer, Topic, TopicCapability, TopicPayload, WallTime,
};
use rune::{Env, Runtime};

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
    fs::create_dir_all(dir.join("config")).unwrap();
    dir
}

const CLOCK_TOPIC: TopicCapability = TopicCapability::try_new(CapabilityName::Clock).unwrap();

struct BenchWidget;

impl GaryPlugin for BenchWidget {
    type State = String;
    type Event = Never;
    type Timer = Never;

    const ID: &'static str = "bench.widget";
    const NAME: &'static str = "Bench Widget";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [TopicCapability] = &[CLOCK_TOPIC];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

    fn init() -> (Self::State, Vec<PluginEffect<Self::Timer>>) {
        ("12:00".to_owned(), Vec::new())
    }

    fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
        Ok(())
    }

    fn step(
        state: Self::State,
        input: PluginInput<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<PluginEffect<Self::Timer>>) {
        let next = match input {
            PluginInput::Topic(TopicPayload::Clock(snap)) => snap.formatted.to_string(),
            PluginInput::Topic(_)
            | PluginInput::Action(_)
            | PluginInput::TimerFired(_)
            | PluginInput::Surface(_)
            | PluginInput::MediaKey(_)
            | PluginInput::AsyncCompleted { .. } => state,
        };
        (next, Vec::new())
    }

    fn render(state: &Self::State, surface: Surface, _topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                ui.menu_bar_item(MenuBarItem::new("Bench"), |ui| {
                    ui.label(Label::new(state.clone()));
                });
            }
            Surface::Panel => {
                ui.panel(200.0, |ui| {
                    ui.label(Label::new(state.clone()));
                });
            }
            Surface::Osd => {}
        }
    }
}

fn bench_builtin() -> BuiltinPlugin {
    BuiltinPlugin {
        manifest: manifest_for::<BenchWidget>().unwrap(),
        instantiate: || Ok(Box::new(PluginRuntime::<BenchWidget>::new_slot()?)),
    }
}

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
            "entryPoints": { "bar-widget": "native" },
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

    let clock_topic = Topic::Capability(CLOCK_TOPIC);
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

    let addr = SurfaceAddress::parse("bench.w0:popover").unwrap();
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

fn bench_shell_driver() -> Vec<BenchResult> {
    let mut results = Vec::new();
    let root = make_temp_root("driver");
    let paths = GaryPaths::under_root(&root);
    fs::write(
        paths.shell_config(),
        serde_json::json!({
            "enabled": ["bench.widget"],
            "bar": { "right": ["bench.widget"] }
        })
        .to_string(),
    )
    .unwrap();
    let platform = Arc::new(FakePlatform::default());

    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform: Arc::clone(&platform) as Arc<dyn gary_types::Platform>,
        drives_system: false,
        paths,
        own_pid: Pid::new(200).unwrap(),
        displays: sample_displays(),
        extra_builtins: vec![bench_builtin()],
    })
    .unwrap();

    let clock_topic = Topic::Capability(CLOCK_TOPIC);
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

    let mount_addr = SurfaceAddress::parse("bench.widget:popover").unwrap();
    results.push(measure("shell/mount_measure_surface", 3, 25, || {
        t_ms += 1;
        driver.dispatch(
            Instant::from_millis(t_ms),
            WallTime::EPOCH,
            Event::ShowSurface {
                address: mount_addr.clone(),
                origin: Some(Rect::new(40.0, 38.0, 200.0, 120.0)),
                layer: SurfaceLayer::Overlay,
                focusable: true,
            },
        );
        t_ms += 1;
        driver.dispatch(
            Instant::from_millis(t_ms),
            WallTime::EPOCH,
            Event::HideSurface {
                address: mount_addr.clone(),
            },
        );
    }));

    drop(fs::remove_dir_all(&root));
    results
}

fn bench_protocol_and_socket() -> Vec<BenchResult> {
    let mut results = Vec::new();
    let req = Request::Summon {
        target: SurfaceAddress::parse("bench.widget:popover").unwrap(),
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
