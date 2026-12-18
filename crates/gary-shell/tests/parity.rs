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
