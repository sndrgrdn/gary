#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::GaryPaths;
use gary_core::Event;
use gary_shell::{ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::FakePlatform;
use gary_types::topic_payload::ClockSnapshot;
use gary_types::{
    CapabilityName, DisplayId, DisplayInfo, Instant, MediaKey, Modifiers, Pid, Platform, PluginId,
    PluginKind, Rect, SlotKey, Topic, TopicCapability, TopicPayload, WallTime,
};
use gary_wasm::UiEvent;
use rune::{Cx, El, Env, Runtime};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

fn temp_root(tag: &str) -> PathBuf {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("gary-wasm-shell-{}-{tag}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&dir).is_ok());
    dir
}

fn test_display() -> DisplayInfo {
    DisplayInfo {
        id: DisplayId::parse("main-display").expect("display id"),
        index: 0,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: None,
        refresh_rate: 120,
    }
}

fn boot_driver(root: &Path, shell_json: &str) -> ShellDriver {
    let paths = GaryPaths::under_root(root);
    fs::create_dir_all(&paths.config_dir).expect("mkdir config");
    fs::write(paths.shell_config(), shell_json).expect("write shell.json");
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: false,
        paths,
        own_pid: Pid::new(4242).expect("pid"),
        displays: vec![test_display()],
    })
    .expect("boot driver")
}

struct BarState {
    driver: ShellDriver,
}

fn bar_view(state: &BarState, cx: &mut Cx<BarState>) -> El {
    state.driver.render_bar(0, cx)
}

#[test]
fn shell_driver_rejects_corrupt_wasm_and_preserves_invariants() {
    let root = temp_root("corrupt");
    let plugin_dir = root.join("config/plugins/user.corrupt");
    fs::create_dir_all(&plugin_dir).expect("mkdir plugin");
    fs::write(
        plugin_dir.join("manifest.json"),
        r#"{
            "schemaVersion": 2,
            "id": "user.corrupt",
            "kinds": ["bar-widget"],
            "entryPoints": { "bar-widget": "bad.wasm" }
        }"#,
    )
    .expect("write manifest");
    fs::write(plugin_dir.join("bad.wasm"), b"not a valid wasm component").expect("write bad wasm");

    let driver = boot_driver(
        &root,
        r#"{
            "enabled": ["user.corrupt"],
            "bar": { "right": ["user.corrupt"] }
        }"#,
    );
    driver.check_invariants().expect("invariants hold");
    assert_eq!(driver.loaded_vm_count(), 0);
    assert!(
        driver.next_timer_deadline().is_some(),
        "shell should arm restart backoff timer after corrupt wasm failure"
    );
    drop(fs::remove_dir_all(&root));
}

#[test]
fn shell_driver_runs_live_clock_osd_and_audio_wasm_plugins() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let wasm_dir = repo_root.join("tmp/gary-rust-sdk/target/wasm32-wasip2/release");
    let clock_wasm = wasm_dir.join("gary_plugin_clock.wasm");
    let osd_wasm = wasm_dir.join("gary_plugin_osd.wasm");
    let audio_wasm = wasm_dir.join("gary_plugin_audio.wasm");
    if !(clock_wasm.is_file() && osd_wasm.is_file() && audio_wasm.is_file()) {
        eprintln!("skipping live wasm test: spike wasm binaries not built");
        return;
    }

    let root = temp_root("live-wasm");
    let plugins_dir = root.join("config/plugins");

    let clock_dir = plugins_dir.join("user.clock");
    fs::create_dir_all(&clock_dir).expect("mkdir clock");
    fs::copy(&clock_wasm, clock_dir.join("clock.wasm")).expect("copy clock");
    fs::write(
        clock_dir.join("manifest.json"),
        r#"{
            "schemaVersion": 2,
            "id": "user.clock",
            "kinds": ["bar-widget"],
            "entryPoints": { "bar-widget": "clock.wasm" },
            "subscribes": ["clock"]
        }"#,
    )
    .expect("write clock manifest");

    let osd_dir = plugins_dir.join("user.osd");
    fs::create_dir_all(&osd_dir).expect("mkdir osd");
    fs::copy(&osd_wasm, osd_dir.join("osd.wasm")).expect("copy osd");
    fs::write(
        osd_dir.join("manifest.json"),
        r#"{
            "schemaVersion": 2,
            "id": "user.osd",
            "kinds": ["overlay"],
            "entryPoints": { "overlay": "osd.wasm" },
            "surfaces": { "overlay": ["osd"] },
            "uses": ["audio", "brightness"],
            "subscribes": ["audio", "brightness"],
            "mediakeys": ["volume-up", "volume-down", "mute"],
            "keepLoaded": ["overlay"]
        }"#,
    )
    .expect("write osd manifest");

    let audio_dir = plugins_dir.join("user.audio");
    fs::create_dir_all(&audio_dir).expect("mkdir audio");
    fs::copy(&audio_wasm, audio_dir.join("audio.wasm")).expect("copy audio");
    fs::write(
        audio_dir.join("manifest.json"),
        r#"{
            "schemaVersion": 2,
            "id": "user.audio",
            "kinds": ["bar-widget", "panel"],
            "entryPoints": {
                "bar-widget": "audio.wasm",
                "panel": "audio.wasm"
            },
            "uses": ["audio"],
            "subscribes": ["audio"]
        }"#,
    )
    .expect("write audio manifest");

    let mut driver = boot_driver(
        &root,
        r#"{
            "enabled": ["user.clock", "user.osd", "user.audio"],
            "bar": { "right": ["user.audio", "user.clock"] }
        }"#,
    );
    driver.check_invariants().expect("invariants after boot");

    let clock_id = PluginId::parse("user.clock").expect("clock id");
    let osd_id = PluginId::parse("user.osd").expect("osd id");
    let audio_id = PluginId::parse("user.audio").expect("audio id");
    assert!(driver.has_plugin_vm(&clock_id));
    assert!(driver.has_plugin_vm(&osd_id));
    assert!(driver.has_plugin_vm(&audio_id));

    let call_err = driver
        .dispatch_call(&audio_id, Some(PluginKind::BarWidget), "foo", &[])
        .expect_err("wasm slot rejects script call");
    assert!(call_err.contains("is a Wasm plugin"), "got: {call_err}");

    driver.dispatch(
        Instant::from_millis(10),
        WallTime::EPOCH,
        Event::TopicPublished {
            topic: Topic::Capability(TopicCapability::new(CapabilityName::Clock).expect("clock")),
            value: TopicPayload::Clock(ClockSnapshot {
                unix: 1_700_000_000,
                hour: 9,
                minute: 41,
                second: 0,
                text: "09:41".into(),
                formatted: "09:41".into(),
            }),
        },
    );
    driver.check_invariants().expect("invariants after clock");

    driver.dispatch(
        Instant::from_millis(20),
        WallTime::EPOCH,
        Event::MediaKeyPressed {
            key: MediaKey::VolumeUp,
            down: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
    );
    driver
        .check_invariants()
        .expect("invariants after media key");
    assert!(
        driver.next_timer_deadline().is_some(),
        "osd must arm a hide timer after VolumeUp"
    );

    let fired = driver.fire_due_timers(Instant::from_millis(2_000), WallTime::EPOCH);
    assert!(fired >= 1, "osd hide timer must fire");
    driver.check_invariants().expect("invariants after timer");

    let audio_bar_slot = SlotKey::new(audio_id.clone(), PluginKind::BarWidget);
    driver.enqueue_wasm_ui_event(audio_bar_slot, UiEvent::Press(1));
    driver.flush_capability_commands(Instant::from_millis(2_010), WallTime::EPOCH);
    driver
        .check_invariants()
        .expect("invariants after ui event");

    let mut rt = Runtime::new(
        BarState { driver },
        bar_view,
        (1512.0, 38.0),
        Env::new(true, 2.0),
    );
    let _ = rt.frame(0.0);
    let has_clock_text = rt
        .elements()
        .iter()
        .any(|e| e.text.as_deref() == Some("09:41"));
    assert!(has_clock_text, "rendered Rune bar must contain 09:41");

    drop(fs::remove_dir_all(&root));
}
