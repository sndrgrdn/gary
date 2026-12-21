#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::GaryPaths;
use gary_core::Event;
use gary_protocol::Request;
use gary_shell::{
    OverlayCommand, PluginCheckOptions, ShellDriver, ShellDriverConfig, check_plugin_dir,
};
use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::topic_payload::ClockSnapshot;
use gary_types::{
    AudioScope, AwakeMode, CapabilityName, DisplayId, DisplayInfo, Instant, MediaKey, Modifiers,
    Pid, Platform, PluginId, PluginKind, Rect, SlotKey, SurfaceAddress, SurfaceName, Topic,
    TopicCapability, TopicPayload, WallTime,
};
use rune::{Cx, El, Env, Runtime};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

fn temp_root(tag: &str) -> PathBuf {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("gary-wasm-shell-{}-{tag}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&dir).is_ok());
    dir
}

fn probe_wasm_path() -> PathBuf {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/wasm-probe/probe.wasm");
    assert!(
        path.is_file(),
        "hermetic wasm-probe fixture missing at {}",
        path.display()
    );
    path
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

fn boot_driver_with_platform(
    root: &Path,
    shell_json: &str,
    platform: Arc<FakePlatform>,
) -> ShellDriver {
    let paths = GaryPaths::under_root(root);
    fs::create_dir_all(&paths.config_dir).expect("mkdir config");
    fs::write(paths.shell_config(), shell_json).expect("write shell.json");
    let platform_dyn: Arc<dyn Platform> = platform;
    ShellDriver::boot(ShellDriverConfig {
        platform: platform_dyn,
        drives_system: false,
        paths,
        own_pid: Pid::new(4242).expect("pid"),
        displays: vec![test_display()],
    })
    .expect("boot driver")
}

fn boot_driver(root: &Path, shell_json: &str) -> ShellDriver {
    boot_driver_with_platform(root, shell_json, Arc::new(FakePlatform::new()))
}

fn install_probe_plugin(root: &Path, id: &str, manifest_json: &str) -> PathBuf {
    let plugin_dir = root.join("config/plugins").join(id);
    fs::create_dir_all(&plugin_dir).expect("mkdir probe plugin");
    fs::copy(probe_wasm_path(), plugin_dir.join("probe.wasm")).expect("copy probe.wasm");
    fs::write(plugin_dir.join("manifest.json"), manifest_json).expect("write probe manifest");
    plugin_dir
}

fn send_ipc(driver: &mut ShellDriver, now_ms: u64, req: &Request) -> serde_json::Value {
    let line = req.encode_line().expect("encode request");
    let reply = driver.handle_ipc_line(Instant::from_millis(now_ms), WallTime::EPOCH, &line);
    serde_json::from_str(&reply).expect("decode response json")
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
fn shell_driver_runs_probe_wasm_lifecycle_media_keys_and_cli_inspect() {
    let root = temp_root("probe-e2e");
    install_probe_plugin(
        &root,
        "user.probe",
        r#"{
            "schemaVersion": 2,
            "id": "user.probe",
            "kinds": ["bar-widget", "menu", "overlay"],
            "entryPoints": {
                "bar-widget": "probe.wasm",
                "menu": "probe.wasm",
                "overlay": "probe.wasm"
            },
            "surfaces": {
                "menu": ["main"],
                "overlay": ["osd"]
            },
            "uses": ["audio", "brightness", "bluetooth", "wifi", "power", "nowplaying"],
            "subscribes": ["clock", "audio", "brightness", "bluetooth", "wifi", "battery", "focus", "nowplaying"],
            "mediakeys": ["volume-up", "volume-down", "mute", "brightness-up", "brightness-down"],
            "keepLoaded": ["overlay"]
        }"#,
    );

    let fake = Arc::new(FakePlatform::new());
    let mut driver = boot_driver_with_platform(
        &root,
        r#"{
            "enabled": ["user.probe"],
            "bar": { "right": ["user.probe"] }
        }"#,
        Arc::clone(&fake),
    );
    driver.check_invariants().expect("invariants after boot");

    let probe_id = PluginId::parse("user.probe").expect("probe id");
    assert!(driver.has_plugin_vm(&probe_id));
    let _boot_cmds = driver.drain_overlay_commands();

    let call_err = driver
        .dispatch_call(&probe_id, Some(PluginKind::BarWidget), "foo", &[])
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

    // Hardware media key opens OSD overlay and arms a 1500ms dismiss timer.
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
    let cmds = driver.drain_overlay_commands();
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            OverlayCommand::MountSurface { slot, surface, .. }
                if slot.plugin == probe_id && surface.as_str() == "osd"
        )),
        "VolumeUp must mount osd surface: {cmds:?}"
    );
    assert!(driver.next_timer_deadline().is_some());

    // Firing the OSD hide timer parks the OSD surface.
    let fired = driver.fire_due_timers(Instant::from_millis(2_000), WallTime::EPOCH);
    assert!(fired >= 1, "osd hide timer must fire");
    let park_cmds = driver.drain_overlay_commands();
    assert!(
        park_cmds.iter().any(|c| matches!(
            c,
            OverlayCommand::ParkSurface { slot, surface, .. }
                if slot.plugin == probe_id && surface.as_str() == "osd"
        )),
        "osd hide timer must park osd surface: {park_cmds:?}"
    );
    driver
        .check_invariants()
        .expect("invariants after osd park");

    // Expiring the 60s park timer unmounts the surface cleanly.
    let _expired = driver.fire_due_timers(Instant::from_millis(70_000), WallTime::EPOCH);
    let unmount_cmds = driver.drain_overlay_commands();
    assert!(
        unmount_cmds.iter().any(|c| matches!(
            c,
            OverlayCommand::UnmountSurface { slot, surface, .. }
                if slot.plugin == probe_id && surface.as_str() == "osd"
        )),
        "park expiration must unmount osd surface: {unmount_cmds:?}"
    );

    // CLI inspect Click on the Wasm bar widget toggles `"main"` open.
    drop(driver.take_dirty_overlays());
    let click_bar = send_ipc(
        &mut driver,
        70_100,
        &Request::Click {
            target: SurfaceAddress::new(probe_id.clone(), SurfaceName::parse("bar").expect("bar")),
            key: "Probe".to_owned(),
        },
    );
    assert_eq!(click_bar["status"], "ok");
    assert_eq!(click_bar["value"]["handled"], true);
    let mount_main = driver.drain_overlay_commands();
    assert!(
        mount_main.iter().any(|c| matches!(
            c,
            OverlayCommand::MountSurface { slot, surface, .. }
                if slot.plugin == probe_id && surface.as_str() == "main"
        )),
        "clicking bar pill must mount main popover: {mount_main:?}"
    );
    let dirty_after_mount = driver.take_dirty_overlays();
    assert!(
        dirty_after_mount.bar_dirty,
        "sibling bar-widget must be notified and dirtied when popover opens"
    );

    // CLI inspect Action on the Wasm `"main"` popover toggles audio mute and records host mutation.
    drop(fake.take_mutations());
    let mute_resp = send_ipc(
        &mut driver,
        70_200,
        &Request::Action {
            target: SurfaceAddress::new(
                probe_id.clone(),
                SurfaceName::parse("main").expect("main"),
            ),
            name: "Audio Mute".to_owned(),
        },
    );
    assert_eq!(mute_resp["status"], "ok");
    assert_eq!(mute_resp["value"]["handled"], true);
    let mutations = fake.take_mutations();
    assert!(
        mutations
            .iter()
            .any(|m| matches!(m, FakeMutation::SetAudioMuted(AudioScope::Output, true))),
        "expected SetAudioMuted(Output, true), got: {mutations:?}"
    );

    // CLI inspect Click on `builtin.bar` toggles `"main"` closed cleanly.
    drop(driver.drain_overlay_commands());
    let click_builtin = send_ipc(
        &mut driver,
        70_300,
        &Request::Click {
            target: SurfaceAddress::new(
                PluginId::parse("builtin.bar").expect("builtin.bar"),
                SurfaceName::parse("main").expect("main"),
            ),
            key: "Probe".to_owned(),
        },
    );
    assert_eq!(click_builtin["status"], "ok");
    assert_eq!(click_builtin["value"]["handled"], true);
    let close_main = driver.drain_overlay_commands();
    assert!(
        close_main.iter().any(|c| matches!(
            c,
            OverlayCommand::ParkSurface { slot, surface, .. }
                if slot.plugin == probe_id && surface.as_str() == "main"
        )),
        "second bar click must toggle main popover closed: {close_main:?}"
    );

    // CLI inspect Scroll on the Wasm bar widget changes volume and summons `"osd"`.
    let scroll_resp = send_ipc(
        &mut driver,
        70_400,
        &Request::Scroll {
            target: SurfaceAddress::new(probe_id.clone(), SurfaceName::parse("bar").expect("bar")),
            dx: 0.0,
            dy: 12.0,
        },
    );
    assert_eq!(scroll_resp["status"], "ok");
    assert_eq!(scroll_resp["value"]["handled"], true);
    let scroll_mutations = fake.take_mutations();
    assert!(
        scroll_mutations
            .iter()
            .any(|m| matches!(m, FakeMutation::SetAudioVolume(AudioScope::Output, _))),
        "expected SetAudioVolume from bar scroll, got: {scroll_mutations:?}"
    );
    driver
        .check_invariants()
        .expect("invariants before bar render");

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

#[test]
fn keep_last_good_preserves_running_wasm_vm_on_corrupt_hot_reload() {
    let root = temp_root("keep-last-good");
    let plugin_dir = install_probe_plugin(
        &root,
        "user.probe",
        r#"{
            "schemaVersion": 2,
            "id": "user.probe",
            "kinds": ["bar-widget"],
            "entryPoints": { "bar-widget": "probe.wasm" },
            "subscribes": ["clock"]
        }"#,
    );

    let mut driver = boot_driver(
        &root,
        r#"{
            "enabled": ["user.probe"],
            "bar": { "right": ["user.probe"] }
        }"#,
    );
    let probe_id = PluginId::parse("user.probe").expect("probe id");
    assert_eq!(driver.loaded_vm_count(), 1);
    driver.check_invariants().expect("invariants before reload");

    // Corrupt the wasm binary on disk and hot-reload.
    fs::write(plugin_dir.join("probe.wasm"), b"corrupt wasm bytes").expect("corrupt wasm");
    let reload = send_ipc(
        &mut driver,
        100,
        &Request::ReloadPlugins {
            plugin: Some(probe_id.clone()),
        },
    );
    assert_eq!(reload["status"], "ok");

    // Old healthy VM must remain loaded and consistent with Shell::slots().
    driver
        .check_invariants()
        .expect("invariants after failed hot reload");
    assert!(driver.has_plugin_vm(&probe_id));
    assert_eq!(driver.loaded_vm_count(), 1);

    // Old VM continues rendering the bar cleanly.
    let mut rt = Runtime::new(
        BarState { driver },
        bar_view,
        (1512.0, 38.0),
        Env::new(true, 2.0),
    );
    let _ = rt.frame(0.0);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("--:--")),
        "kept last-good VM must still render"
    );

    drop(fs::remove_dir_all(&root));
}

#[test]
fn power_awake_survives_hot_reload_and_releases_when_plugin_stops() {
    let root = temp_root("power-awake");
    install_probe_plugin(
        &root,
        "user.power",
        r#"{
            "schemaVersion": 2,
            "id": "user.power",
            "kinds": ["menu"],
            "entryPoints": { "menu": "probe.wasm" },
            "surfaces": { "menu": ["main"] },
            "uses": ["power", "audio", "wifi", "bluetooth"],
            "subscribes": ["focus", "battery"],
            "keepLoaded": ["menu"]
        }"#,
    );
    install_probe_plugin(
        &root,
        "user.clock",
        r#"{
            "schemaVersion": 2,
            "id": "user.clock",
            "kinds": ["bar-widget"],
            "entryPoints": { "bar-widget": "probe.wasm" },
            "subscribes": ["clock"]
        }"#,
    );

    let fake = Arc::new(FakePlatform::new());
    let mut driver = boot_driver_with_platform(
        &root,
        r#"{
            "enabled": ["user.power", "user.clock"],
            "bar": { "right": ["user.clock"] }
        }"#,
        Arc::clone(&fake),
    );
    let power_id = PluginId::parse("user.power").expect("power id");
    drop(driver.take_dirty_overlays());

    // Select `"Display"` on the Segmented control to activate stay-awake.
    let resp = send_ipc(
        &mut driver,
        100,
        &Request::Click {
            target: SurfaceAddress::new(
                power_id.clone(),
                SurfaceName::parse("main").expect("main"),
            ),
            key: "Display".to_owned(),
        },
    );
    assert_eq!(resp["status"], "ok");
    assert_eq!(resp["value"]["handled"], true);
    assert_eq!(fake.stay_awake_mode(), AwakeMode::Display);
    let dirty = driver.take_dirty_overlays();
    assert!(
        !dirty.bar_dirty,
        "unrelated clock bar widget must not be dirtied by PowerAwakeChanged"
    );
    driver
        .check_invariants()
        .expect("invariants after awake on");

    // Hot-reloading the owning plugin preserves stay-awake.
    let reload = send_ipc(
        &mut driver,
        200,
        &Request::ReloadPlugins {
            plugin: Some(power_id),
        },
    );
    assert_eq!(reload["status"], "ok");
    assert_eq!(
        fake.stay_awake_mode(),
        AwakeMode::Display,
        "stay-awake must survive hot reload"
    );
    driver
        .check_invariants()
        .expect("invariants after hot reload");

    // Disabling the owning plugin releases stay-awake back to Off.
    let paths = GaryPaths::under_root(&root);
    fs::write(
        paths.shell_config(),
        r#"{
            "enabled": ["user.clock"],
            "bar": { "right": ["user.clock"] }
        }"#,
    )
    .expect("disable user.power");
    driver
        .reload_from_disk(Instant::from_millis(300), WallTime::EPOCH)
        .expect("reload config");
    assert_eq!(
        fake.stay_awake_mode(),
        AwakeMode::Off,
        "stay-awake must be released when owning plugin stops"
    );
    driver
        .check_invariants()
        .expect("invariants after disabling awake owner");

    drop(fs::remove_dir_all(&root));
}

#[test]
fn bluetooth_discovery_holder_is_released_on_stop() {
    let root = temp_root("bt-holder");
    install_probe_plugin(
        &root,
        "user.bt",
        r#"{
            "schemaVersion": 2,
            "id": "user.bt",
            "kinds": ["menu"],
            "entryPoints": { "menu": "probe.wasm" },
            "surfaces": { "menu": ["main"] },
            "uses": ["bluetooth", "wifi", "audio"],
            "keepLoaded": ["menu"]
        }"#,
    );

    let fake = Arc::new(FakePlatform::new());
    let mut driver = boot_driver_with_platform(
        &root,
        r#"{
            "enabled": ["user.bt"]
        }"#,
        Arc::clone(&fake),
    );
    let bt_id = PluginId::parse("user.bt").expect("bt id");
    let expected_holder = SlotKey::new(bt_id.clone(), PluginKind::Menu).to_string();

    // Toggling "Radio Power" off then on calls bluetooth.discover(true) with holder = slot.to_string().
    let main_addr = SurfaceAddress::new(bt_id, SurfaceName::parse("main").expect("main"));
    let off_resp = send_ipc(
        &mut driver,
        100,
        &Request::Click {
            target: main_addr.clone(),
            key: "Radio Power".to_owned(),
        },
    );
    assert_eq!(off_resp["status"], "ok");
    assert_eq!(off_resp["value"]["handled"], true);
    drop(fake.take_mutations());

    let on_resp = send_ipc(
        &mut driver,
        150,
        &Request::Click {
            target: main_addr,
            key: "Radio Power".to_owned(),
        },
    );
    assert_eq!(on_resp["status"], "ok");
    assert_eq!(on_resp["value"]["handled"], true);
    let start_mutations = fake.take_mutations();
    assert!(
        start_mutations
            .iter()
            .any(|m| m == &FakeMutation::BluetoothDiscover(expected_holder.clone(), true)),
        "expected BluetoothDiscover({expected_holder}, true), got: {start_mutations:?}"
    );

    // Disabling plugin via config reload emits StopVm and releases slot's Bluetooth holder.
    let paths = GaryPaths::under_root(&root);
    fs::write(paths.shell_config(), r#"{ "enabled": [] }"#).expect("disable bt");
    driver
        .reload_from_disk(Instant::from_millis(200), WallTime::EPOCH)
        .expect("reload");
    let stop_mutations = fake.take_mutations();
    assert!(
        stop_mutations
            .iter()
            .any(|m| m == &FakeMutation::StopPluginResources(expected_holder.clone())),
        "StopVm must release holder {expected_holder}: {stop_mutations:?}"
    );
    driver.check_invariants().expect("invariants after stop");

    drop(fs::remove_dir_all(&root));
}

#[test]
fn cancelled_wasm_timer_does_not_fire() {
    let root = temp_root("timer-cancel");
    install_probe_plugin(
        &root,
        "user.osd",
        r#"{
            "schemaVersion": 2,
            "id": "user.osd",
            "kinds": ["overlay"],
            "entryPoints": { "overlay": "probe.wasm" },
            "surfaces": { "overlay": ["osd"] },
            "uses": ["audio"],
            "mediakeys": ["volume-up"],
            "keepLoaded": ["overlay"]
        }"#,
    );

    let mut driver = boot_driver(&root, r#"{ "enabled": ["user.osd"] }"#);
    let osd_id = PluginId::parse("user.osd").expect("osd id");

    // Two VolumeUp presses on the same tick cancel timer #1 and arm timer #2.
    driver.dispatch(
        Instant::from_millis(100),
        WallTime::EPOCH,
        Event::MediaKeyPressed {
            key: MediaKey::VolumeUp,
            down: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
    );
    driver.dispatch(
        Instant::from_millis(100),
        WallTime::EPOCH,
        Event::MediaKeyPressed {
            key: MediaKey::VolumeUp,
            down: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
    );

    // Hiding the OSD cancels timer #2 via on_surface_closed("osd").
    driver.dispatch(
        Instant::from_millis(100),
        WallTime::EPOCH,
        Event::HideSurface {
            address: SurfaceAddress::new(osd_id, SurfaceName::parse("osd").expect("osd")),
        },
    );
    let fired = driver.fire_due_timers(Instant::from_millis(2_000), WallTime::EPOCH);
    assert_eq!(fired, 0, "cancelled wasm timers must not fire");
    driver.check_invariants().expect("invariants");

    drop(fs::remove_dir_all(&root));
}

#[test]
fn check_plugin_dir_validates_probe_wasm_and_catches_failures() {
    let root = temp_root("check-wasm");
    let valid_dir = root.join("valid");
    fs::create_dir_all(valid_dir.join("target")).expect("mkdir valid + target");
    fs::copy(probe_wasm_path(), valid_dir.join("probe.wasm")).expect("copy probe.wasm");
    // Unrelated script under target/ must be ignored when all entry points are Wasm.
    fs::write(
        valid_dir.join("target/unrelated.ts"),
        r#"import * as x from "@gary/nonexistent";"#,
    )
    .expect("write target junk");
    fs::write(
        valid_dir.join("manifest.json"),
        r#"{
            "schemaVersion": 2,
            "id": "user.probe-check",
            "kinds": ["bar-widget", "menu", "overlay", "service"],
            "entryPoints": {
                "bar-widget": "probe.wasm",
                "menu": "probe.wasm",
                "overlay": "probe.wasm",
                "service": "probe.wasm"
            },
            "surfaces": {
                "menu": ["main"],
                "overlay": ["osd"]
            },
            "uses": ["audio", "brightness", "bluetooth", "wifi", "power"],
            "subscribes": ["clock", "audio", "brightness", "battery", "focus"]
        }"#,
    )
    .expect("write valid manifest");

    let report = check_plugin_dir(
        &valid_dir,
        &PluginCheckOptions {
            tree: true,
            ..PluginCheckOptions::default()
        },
    );
    assert!(report.ok, "expected ok report, errors: {:?}", report.errors);
    assert_eq!(report.typecheck, "wasm");
    assert_eq!(report.slots_checked.len(), 4);
    assert!(
        report.surfaces.iter().all(|s| s.element_count > 0),
        "all rendered surfaces must have elements: {:?}",
        report.surfaces
    );

    // Manifest with corrupt Wasm bytes must fail check_plugin_dir.
    let bad_dir = root.join("corrupt");
    fs::create_dir_all(&bad_dir).expect("mkdir corrupt");
    fs::write(bad_dir.join("probe.wasm"), b"corrupt wasm bytes").expect("write corrupt");
    fs::write(
        bad_dir.join("manifest.json"),
        r#"{
            "schemaVersion": 2,
            "id": "user.probe-corrupt",
            "kinds": ["menu"],
            "entryPoints": { "menu": "probe.wasm" },
            "surfaces": { "menu": ["main"] }
        }"#,
    )
    .expect("write corrupt manifest");

    let bad_report = check_plugin_dir(&bad_dir, &PluginCheckOptions::default());
    assert!(!bad_report.ok);
    assert!(
        bad_report
            .errors
            .iter()
            .any(|e| e.contains("wasm boot failed")),
        "expected boot failure error, got: {:?}",
        bad_report.errors
    );

    drop(fs::remove_dir_all(&root));
}
