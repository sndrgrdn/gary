#![forbid(unsafe_code)]

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::GaryPaths;
use gary_core::Event;
use gary_protocol::{Request, Response};
use gary_shell::{OverlayCommand, ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{
    DisplayId, DisplayInfo, Instant, NotchRange, Pid, Platform, Rect, SurfaceAddress, SurfaceLayer,
    WallTime,
};

static NEXT_TMP: AtomicU64 = AtomicU64::new(1);

fn temp_paths() -> GaryPaths {
    let n = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("gary-shell-parity-{}-{n}", std::process::id()));
    drop(fs::create_dir_all(&root));
    GaryPaths::new(
        root.join("config"),
        root.join("data"),
        root.join("gary.sock"),
        root.join("gary.log"),
    )
}

#[allow(clippy::expect_used)]
fn sample_displays() -> Vec<DisplayInfo> {
    vec![DisplayInfo {
        id: DisplayId::parse("cg-1").expect("id"),
        index: 0,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: Some(NotchRange::new(656.0, 856.0).expect("notch")),
        refresh_rate: 120,
    }]
}

#[test]
fn topic_feeds_deduplicate_and_overlay_commands_and_inspect_ipc_work_end_to_end() {
    let paths = temp_paths();
    drop(fs::create_dir_all(&paths.config_dir));
    fs::write(
        paths.shell_config(),
        r#"{
  "enabled": ["gary.clock", "gary.battery"],
  "bar": { "right": ["gary.battery", "gary.clock"] }
}"#,
    )
    .expect("write shell.json");
    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = fake.clone();

    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: true,
        paths: paths.clone(),
        own_pid: Pid::new(4242).expect("pid"),
        displays: sample_displays(),
    })
    .expect("boot");

    assert!(driver.active_feed_count() >= 1);
    assert!(driver.next_wake_deadline().is_some());

    let boot_cmds = driver.drain_overlay_commands();
    assert!(
        boot_cmds
            .iter()
            .any(|c| matches!(c, OverlayCommand::SyncBuiltinBar { enabled: true, .. }))
    );

    let t1 = Instant::from_millis(5_000);
    let w1 = WallTime::from_micros(1_700_000_000_000_000);
    let first = driver.tick_feeds(t1, w1);
    assert!(first >= 1);
    let second = driver.tick_feeds(Instant::from_millis(6_000), w1);
    assert_eq!(second, 0, "unchanged wall/platform values must deduplicate");

    let third = driver.tick_feeds(
        Instant::from_millis(7_000),
        WallTime::from_micros(1_700_000_001_000_000),
    );
    assert!(third >= 1);

    driver.dispatch(
        Instant::from_millis(8_000),
        w1,
        Event::TopEdgeEntered {
            display: DisplayId::parse("cg-1").expect("id"),
            native_menu_bar_shown: true,
        },
    );
    let _ = driver.fire_due_timers(Instant::from_millis(9_000), w1);
    let reveal_cmds = driver.drain_overlay_commands();
    assert!(
        reveal_cmds
            .iter()
            .any(|c| matches!(c, OverlayCommand::SetBarOverlayReveal { aside: true, .. }))
            || driver.next_timer_deadline().is_some()
    );

    let bar_addr = SurfaceAddress::parse("builtin.bar:main").expect("addr");
    let tree_req = Request::Tree {
        target: bar_addr.clone(),
    }
    .encode_line()
    .expect("enc");
    let tree_resp = Response::decode_line(&driver.handle_ipc_line(t1, w1, &tree_req)).expect("dec");
    match tree_resp {
        Response::Ok { value } => {
            assert_eq!(value["kind"], "bar");
            assert_eq!(value["displays"].as_array().map(Vec::len), Some(1));
        }
        Response::Error { message } => panic!("tree failed: {message}"),
    }

    let frames_req = Request::Frames { seconds: 1 }.encode_line().expect("enc");
    let frames_resp =
        Response::decode_line(&driver.handle_ipc_line(t1, w1, &frames_req)).expect("dec");
    match frames_resp {
        Response::Ok { value } => {
            assert!(value["activeFeeds"].as_u64().unwrap_or(0) >= 1);
            assert_eq!(value["displays"], 1);
        }
        Response::Error { message } => panic!("frames failed: {message}"),
    }

    let cap_path = paths.config_dir.join("capture.png");
    let cap_req = Request::Capture {
        target: bar_addr.clone(),
        output_path: cap_path.display().to_string(),
    }
    .encode_line()
    .expect("enc");
    let cap_resp = Response::decode_line(&driver.handle_ipc_line(t1, w1, &cap_req)).expect("dec");
    assert!(matches!(cap_resp, Response::Ok { .. }));
    assert!(cap_path.is_file());

    driver.dispatch(
        Instant::from_millis(10_000),
        w1,
        Event::ShowSurface {
            address: bar_addr,
            origin: None,
            layer: SurfaceLayer::Overlay,
            focusable: true,
        },
    );

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn symbol_cache_rejects_non_finite_and_bounds_entries_and_dock_restores_prior_autohide() {
    use gary_script::SymbolProvider;
    use gary_shell::PlatformSymbolProvider;

    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = fake.clone();
    let provider = PlatformSymbolProvider::new(Arc::clone(&platform), 2);

    assert!(provider.resolve("clock", f32::NAN).is_none());
    assert!(provider.resolve("clock", f32::INFINITY).is_none());
    assert!(provider.resolve("clock", 0.0).is_none());
    assert!(provider.resolve("clock", -4.0).is_none());
    assert!(provider.resolve("", 14.0).is_none());
    assert_eq!(provider.cached_count(), 0);

    for i in 0..600 {
        let _ = provider.resolve(&format!("sym.{i}"), 14.0);
        assert!(provider.cached_count() <= 512);
    }

    // Verify Dock autohide prior preference is restored when Dock reserve is released.
    let paths = temp_paths();
    let _ = fake.set_dock_autohide(true);
    drop(fake.take_mutations());
    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: true,
        paths: paths.clone(),
        own_pid: Pid::new(4242).expect("pid"),
        displays: sample_displays(),
    })
    .expect("boot");

    // Idle tick must leave dirty flags clean after draining boot dirty state.
    drop(driver.take_dirty_overlays());
    let _ = driver.tick_feeds(Instant::from_millis(2_000), WallTime::EPOCH);
    let clean = driver.take_dirty_overlays();
    assert!(!clean.bar_dirty);
    assert!(!clean.toasts_dirty);
    assert!(clean.dirty_surfaces.is_empty());

    let owner = gary_types::SlotKey::new(
        gary_types::PluginId::parse("user.dock").expect("id"),
        gary_types::PluginKind::Service,
    );
    driver.dispatch(
        Instant::from_millis(3_000),
        WallTime::EPOCH,
        Event::ClaimDockReserve {
            owner: owner.clone(),
            edge: gary_types::DockEdge::Bottom,
            size: 48.0,
        },
    );
    driver.dispatch(
        Instant::from_millis(4_000),
        WallTime::EPOCH,
        Event::ReleaseDockReserve { owner },
    );
    assert_eq!(fake.get_dock_autohide(), Some(true));

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn toast_expires_on_ttl_and_stopping_plugin_releases_hotkeys_and_hyperkey() {
    let paths = temp_paths();
    let plugin_dir = paths.user_plugins_dir().join("user.inputs");
    fs::create_dir_all(&plugin_dir).expect("mkdir plugin");
    fs::write(
        plugin_dir.join("manifest.json"),
        r#"{
  "schemaVersion": 2,
  "id": "user.inputs",
  "name": "Inputs",
  "kinds": ["service"],
  "entryPoints": { "service": "svc.ts" },
  "uses": { "service": ["toast", "hotkeys", "hyperkey"] }
}"#,
    )
    .expect("write manifest");
    fs::write(
        plugin_dir.join("svc.ts"),
        r#"
const toast = require("@gary/toast");
const hk = require("@gary/hotkeys");
const hyper = require("@gary/hyperkey");
export function activate() {
  toast.show("Ready", "Loaded", "info", 500);
  hk.register("open", "hyper+m");
  hyper.start({ shift: false, tap: "escape" });
  return true;
}
"#,
    )
    .expect("write svc.ts");
    fs::write(paths.shell_config(), r#"{ "enabled": ["user.inputs"] }"#).expect("write shell.json");

    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = fake.clone();
    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: true,
        paths: paths.clone(),
        own_pid: Pid::new(4242).expect("pid"),
        displays: sample_displays(),
    })
    .expect("boot");

    let call_req = Request::Call {
        plugin: gary_types::PluginId::parse("user.inputs").expect("id"),
        method: "activate".to_owned(),
        args: Vec::new(),
    }
    .encode_line()
    .expect("enc");
    let t0 = Instant::from_millis(1_000);
    let _ = driver.handle_ipc_line(t0, WallTime::EPOCH, &call_req);

    // Capability commands emitted during Request::Call must flush immediately without an extra dispatch.
    assert_eq!(driver.toasts().len(), 1);
    let reg_cmds = driver.drain_overlay_commands();
    assert!(
        reg_cmds
            .iter()
            .any(|c| matches!(c, OverlayCommand::RegisterHotkey { id, .. } if id == "open"))
    );
    assert!(
        fake.take_mutations()
            .iter()
            .any(|m| matches!(m, FakeMutation::SetHyperKey(Some(_))))
    );

    // Advance past the 500ms toast TTL and verify expiry + dirty flag.
    drop(driver.take_dirty_overlays());
    let expired = driver.tick_feeds(Instant::from_millis(2_000), WallTime::EPOCH);
    assert_eq!(expired, 1);
    assert!(driver.toasts().is_empty());
    assert!(driver.take_dirty_overlays().toasts_dirty);

    // Disable the plugin and verify StopVm releases both the hotkey and HyperKey hold.
    fs::write(paths.shell_config(), r#"{ "enabled": [] }"#).expect("disable plugin");
    driver
        .reload_from_disk(Instant::from_millis(3_000), WallTime::EPOCH)
        .expect("reload");
    let unreg_cmds = driver.drain_overlay_commands();
    assert!(
        unreg_cmds
            .iter()
            .any(|c| matches!(c, OverlayCommand::UnregisterHotkey { id, .. } if id == "open"))
    );
    assert!(
        fake.take_mutations()
            .iter()
            .any(|m| matches!(m, FakeMutation::SetHyperKey(None)))
    );

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn per_plugin_settings_wire_hyperkey_and_app_shortcuts_with_live_config_reload() {
    let paths = temp_paths();
    let hk_dir = paths.user_plugins_dir().join("sndrgrdn.hyper-key");
    let as_dir = paths.user_plugins_dir().join("sndrgrdn.app-shortcuts");
    fs::create_dir_all(&hk_dir).expect("mkdir hyper-key");
    fs::create_dir_all(&as_dir).expect("mkdir app-shortcuts");

    fs::write(
        hk_dir.join("manifest.json"),
        r#"{
  "schemaVersion": 2,
  "id": "sndrgrdn.hyper-key",
  "name": "Hyper Key",
  "kinds": ["service"],
  "entryPoints": { "service": "service.ts" },
  "uses": { "service": ["hyperkey"] }
}"#,
    )
    .expect("write hyper manifest");
    fs::write(
        hk_dir.join("service.ts"),
        r#"
const config = require("@gary/config");
const hyperkey = require("@gary/hyperkey");
const opts: Record<string, any> = {};
const key = config.get("key");
const shift = config.get("shift");
const tap = config.get("tap");
if (typeof key === "string") opts.key = key;
if (typeof shift === "boolean") opts.shift = shift;
if (typeof tap === "string" || tap === null) opts.tap = tap;
hyperkey.start(opts);
"#,
    )
    .expect("write hyper service");

    fs::write(
        as_dir.join("manifest.json"),
        r#"{
  "schemaVersion": 2,
  "id": "sndrgrdn.app-shortcuts",
  "name": "App Shortcuts",
  "kinds": ["service"],
  "entryPoints": { "service": "service.ts" },
  "uses": { "service": ["hotkeys", "apps"] }
}"#,
    )
    .expect("write shortcuts manifest");
    fs::write(
        as_dir.join("service.ts"),
        r#"
const config = require("@gary/config");
const hotkeys = require("@gary/hotkeys");
const apps = require("@gary/apps");
const shortcuts = config.get("shortcuts") || {};
for (const [keys] of Object.entries(shortcuts)) {
  hotkeys.register(keys, keys);
}
export function onHotkey(id: string) {
  const target = shortcuts[id];
  if (typeof target === "string") {
    apps.activate(target);
  }
}
"#,
    )
    .expect("write shortcuts service");

    fs::write(
        paths.shell_config(),
        r#"{
  "enabled": ["sndrgrdn.hyper-key", "sndrgrdn.app-shortcuts"],
  "settings": {
    "sndrgrdn.hyper-key": { "key": "rightCommand", "shift": true, "tap": "escape" },
    "sndrgrdn.app-shortcuts": {
      "shortcuts": {
        "hyper+return": "com.superlogical.rex",
        "hyper+shift+\\": "com.1password.1password",
        "hyper+shift+[": "~/Applications/Chromium Apps.localized/YouTube.app"
      }
    }
  }
}"#,
    )
    .expect("write shell.json");

    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = fake.clone();
    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: true,
        paths: paths.clone(),
        own_pid: Pid::new(4242).expect("pid"),
        displays: sample_displays(),
    })
    .expect("boot");

    let muts = fake.take_mutations();
    assert!(
        muts.iter().any(|m| matches!(
            m,
            FakeMutation::SetHyperKey(Some(spec))
                if spec.trigger == gary_types::HyperKeyTrigger::Side(gary_types::ModifierSide::RightCommand)
                    && spec.modifiers == gary_types::Modifiers::HYPER.union(gary_types::Modifiers::SHIFT)
                    && spec.tap == Some(gary_types::HyperKeyTap::Key(gary_types::KeyName::parse("escape").expect("esc")))
        )),
        "expected HyperKeySpec from per-plugin shell.json settings, got: {muts:?}"
    );

    let cmds = driver.drain_overlay_commands();
    let reg_ids: Vec<String> = cmds
        .iter()
        .filter_map(|c| match c {
            OverlayCommand::RegisterHotkey { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect();
    assert!(
        reg_ids.contains(&"hyper+return".to_owned()),
        "got {reg_ids:?}"
    );
    assert!(
        reg_ids.contains(&"hyper+shift+\\".to_owned()),
        "got {reg_ids:?}"
    );
    assert!(
        reg_ids.contains(&"hyper+shift+[".to_owned()),
        "got {reg_ids:?}"
    );

    // Dispatch onHotkey for `hyper+shift+\` and verify `apps.activate` fires with exact bundle id.
    let slot = gary_types::SlotKey::new(
        gary_types::PluginId::parse("sndrgrdn.app-shortcuts").expect("id"),
        gary_types::PluginKind::Service,
    );
    let _ = driver
        .call_slot_json(
            &slot,
            "onHotkey",
            &[serde_json::Value::String("hyper+shift+\\".to_owned())],
        )
        .expect("onHotkey");
    driver.flush_capability_commands(Instant::from_millis(500), WallTime::EPOCH);
    let act_muts = fake.take_mutations();
    assert!(
        act_muts
            .iter()
            .any(|m| matches!(m, FakeMutation::ActivateApp(a) if a == "com.1password.1password")),
        "expected ActivateApp(com.1password.1password), got {act_muts:?}"
    );

    // Edit shell.json settings and verify reload_from_disk reloads affected plugins automatically.
    fs::write(
        paths.shell_config(),
        r#"{
  "enabled": ["sndrgrdn.hyper-key", "sndrgrdn.app-shortcuts"],
  "settings": {
    "sndrgrdn.hyper-key": { "key": "capsLock", "shift": false },
    "sndrgrdn.app-shortcuts": {
      "shortcuts": {
        "hyper+m": "com.apple.Music"
      }
    }
  }
}"#,
    )
    .expect("update shell.json");

    driver
        .reload_from_disk(Instant::from_millis(1_000), WallTime::EPOCH)
        .expect("reload_from_disk");

    let muts2 = fake.take_mutations();
    assert!(
        muts2.iter().any(|m| matches!(
            m,
            FakeMutation::SetHyperKey(Some(spec))
                if spec.trigger == gary_types::HyperKeyTrigger::CapsLock
                    && spec.modifiers == gary_types::Modifiers::HYPER
                    && spec.tap.is_none()
        )),
        "expected updated CapsLock HyperKeySpec after settings reload, got {muts2:?}"
    );
    let cmds2 = driver.drain_overlay_commands();
    assert!(
        cmds2.iter().any(
            |c| matches!(c, OverlayCommand::UnregisterHotkey { id, .. } if id == "hyper+return")
        ),
        "expected old shortcut unregistered on settings reload, got {cmds2:?}"
    );
    assert!(
        cmds2
            .iter()
            .any(|c| matches!(c, OverlayCommand::RegisterHotkey { id, .. } if id == "hyper+m")),
        "expected new shortcut registered on settings reload, got {cmds2:?}"
    );

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn state_call_rpc_routes_same_plugin_cross_plugin_errors_and_releases_resources_on_stop() {
    let paths = temp_paths();
    let svc_dir = paths.user_plugins_dir().join("user.backend");
    let cli_dir = paths.user_plugins_dir().join("user.caller");
    fs::create_dir_all(&svc_dir).expect("mkdir backend");
    fs::create_dir_all(&cli_dir).expect("mkdir caller");

    fs::write(
        svc_dir.join("manifest.json"),
        r#"{
  "schemaVersion": 2,
  "id": "user.backend",
  "name": "Backend",
  "kinds": ["service", "bar-widget"],
  "entryPoints": { "service": "svc.ts", "bar-widget": "widget.tsx" },
  "uses": { "service": ["bluetooth"] }
}"#,
    )
    .expect("write backend manifest");
    fs::write(
        svc_dir.join("svc.ts"),
        r#"
const bt = require("@gary/bluetooth");
let counter = 0;
export function add(a: number, b: number) {
  counter += a + b;
  return { sum: a + b, counter };
}
export function startScan() {
  bt.discover(true);
  return "scanning";
}
export function explode() {
  throw new Error("boom from backend");
}
"#,
    )
    .expect("write backend svc");
    fs::write(
        svc_dir.join("widget.tsx"),
        r#"
const state = require("@gary/state");
let lastResult: any = null;
export function triggerLocal() {
  state.call("add", 2, 5).then((res: any) => {
    lastResult = res;
  });
  return true;
}
export function readLast() {
  return lastResult;
}
export function render() {
  return <text>ok</text>;
}
"#,
    )
    .expect("write backend widget");

    fs::write(
        cli_dir.join("manifest.json"),
        r#"{
  "schemaVersion": 2,
  "id": "user.caller",
  "name": "Caller",
  "kinds": ["service"],
  "entryPoints": { "service": "svc.ts" }
}"#,
    )
    .expect("write caller manifest");
    fs::write(
        cli_dir.join("svc.ts"),
        r#"
const state = require("@gary/state");
let crossResult: any = null;
let crossError: string | null = null;
let badKindError: string | null = null;

export function runCross() {
  state.call({ plugin: "user.backend", kind: "service" }, "add", 10, 20).then((r: any) => {
    crossResult = r;
  });
  state.call({ plugin: "user.backend" }, "explode").catch((e: any) => {
    crossError = String(e?.message ?? e);
  });
  state.call({ plugin: "user.backend", kind: "nope" }, "add", 1, 1).catch((e: any) => {
    badKindError = String(e?.message ?? e);
  });
  state.call({ plugin: "user.backend" }, "startScan");
  return true;
}

export function results() {
  return { crossResult, crossError, badKindError };
}
"#,
    )
    .expect("write caller svc");

    fs::write(
        paths.shell_config(),
        r#"{ "enabled": ["user.backend", "user.caller"] }"#,
    )
    .expect("write shell.json");

    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = fake.clone();
    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: true,
        paths: paths.clone(),
        own_pid: Pid::new(4242).expect("pid"),
        displays: sample_displays(),
    })
    .expect("boot");

    let backend_widget = gary_types::SlotKey::new(
        gary_types::PluginId::parse("user.backend").expect("id"),
        gary_types::PluginKind::BarWidget,
    );
    let caller_svc = gary_types::SlotKey::new(
        gary_types::PluginId::parse("user.caller").expect("id"),
        gary_types::PluginKind::Service,
    );

    // 1. Trigger same-plugin widget -> service call and cross-plugin service -> service calls.
    let _ = driver
        .call_slot_json(&backend_widget, "triggerLocal", &[])
        .expect("triggerLocal");
    let _ = driver
        .call_slot_json(&caller_svc, "runCross", &[])
        .expect("runCross");
    driver.flush_capability_commands(Instant::from_millis(100), WallTime::EPOCH);

    // Poll VMs once to settle JS Promise microtasks from Completers.
    let mut tx = rune::Tx::default();
    let _ = driver.poll_vms(0.1, &mut tx);
    driver.flush_capability_commands(Instant::from_millis(200), WallTime::EPOCH);

    let local_out = driver
        .call_slot_json(&backend_widget, "readLast", &[])
        .expect("readLast");
    assert_eq!(local_out["sum"], 7);

    let cross_out = driver
        .call_slot_json(&caller_svc, "results", &[])
        .expect("results");
    assert_eq!(cross_out["crossResult"]["sum"], 30);
    assert_eq!(cross_out["crossResult"]["counter"], 37);
    assert!(
        cross_out["crossError"]
            .as_str()
            .is_some_and(|s| s.contains("boom from backend")),
        "expected propagated error, got {cross_out:?}"
    );
    assert!(
        cross_out["badKindError"]
            .as_str()
            .is_some_and(|s| s.contains("unknown kind nope")),
        "expected unknown kind error, got {cross_out:?}"
    );

    // 2. Disable user.backend and verify stop_plugin_resources fires cleanly.
    fs::write(paths.shell_config(), r#"{ "enabled": ["user.caller"] }"#).expect("disable backend");
    driver
        .reload_from_disk(Instant::from_millis(500), WallTime::EPOCH)
        .expect("reload");
    let muts = fake.take_mutations();
    assert!(
        muts.iter()
            .any(|m| matches!(m, FakeMutation::StopPluginResources(h) if h == "user.backend")),
        "expected StopPluginResources(user.backend), got {muts:?}"
    );

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}
