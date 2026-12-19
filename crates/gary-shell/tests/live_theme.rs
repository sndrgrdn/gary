#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use gary_config::{GaryPaths, Palette, Theme};
use gary_protocol::{Request, Response};
use gary_shell::{OverlayCommand, ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    DisplayId, DisplayInfo, Instant, Pid, PluginId, PluginKind, Rect, SlotKey, WallTime,
};
use rune::{Cx, El, Env, Runtime, col};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_paths(label: &str) -> GaryPaths {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "gary-live-theme-{label}-{}-{n}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&root));
    fs::create_dir_all(root.join("config").join("plugins")).expect("mkdir plugins");
    fs::create_dir_all(root.join("support")).expect("mkdir support");
    GaryPaths::under_root(&root)
}

fn cleanup_paths(paths: &GaryPaths) {
    if let Some(root) = paths.config_dir.parent() {
        drop(fs::remove_dir_all(root));
    }
}

fn sample_display() -> DisplayInfo {
    DisplayInfo {
        id: DisplayId::parse("cg-1").expect("display id"),
        index: 0,
        frame: Rect::new(0.0, 0.0, 1440.0, 900.0),
        band: 32.0,
        notch: None,
        refresh_rate: 120,
    }
}

fn write_probe_plugin(plugins_dir: &Path) {
    let dir = plugins_dir.join("user.theme-probe");
    fs::create_dir_all(&dir).expect("mkdir plugin");
    fs::write(
        dir.join("manifest.json"),
        r#"{
            "schemaVersion": 2,
            "id": "user.theme-probe",
            "kinds": ["bar-widget", "menu"],
            "entryPoints": { "bar-widget": "widget.tsx", "menu": "menu.tsx" },
            "surfaces": { "menu": ["popover"] }
        }"#,
    )
    .expect("write manifest");
    fs::write(
        dir.join("widget.tsx"),
        r#"
const theme = require("@gary/theme");
console.log("widget-booted");
export function render(view: any) {
  return <text>{`widget:${theme.tokens().accent}`}</text>;
}
"#,
    )
    .expect("write widget");
    fs::write(
        dir.join("menu.tsx"),
        r#"
const theme = require("@gary/theme");
console.warn("menu-warning");
export function popover(view: any) {
  return <text>{`popover:${theme.tokens().accent}`}</text>;
}
"#,
    )
    .expect("write menu");
}

fn boot_driver(paths: &GaryPaths) -> ShellDriver {
    ShellDriver::boot(ShellDriverConfig {
        platform: Arc::new(FakePlatform::default()),
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(4242).expect("pid"),
        displays: vec![sample_display()],
    })
    .expect("boot driver")
}

struct DriverView {
    driver: ShellDriver,
    menu_slot: SlotKey,
}

fn render_driver_views(app: &DriverView, cx: &mut Cx<DriverView>) -> El {
    col()
        .w_full()
        .h_full()
        .child(app.driver.render_bar(0, cx))
        .child(app.driver.render_surface(&app.menu_slot, "popover", cx))
}

fn dump_texts(rt: &Runtime<DriverView>) -> Vec<String> {
    rt.elements()
        .iter()
        .filter_map(|info| info.text.clone())
        .collect()
}

#[test]
fn apply_live_theme_and_ipc_apply_theme_repaint_bar_widgets_popovers_and_height() {
    let paths = temp_paths("repaint");
    write_probe_plugin(&paths.user_plugins_dir());
    fs::write(
        paths.shell_config(),
        r#"{
            "enabled": ["user.theme-probe"],
            "bar": { "left": ["user.theme-probe"] }
        }"#,
    )
    .expect("write shell.json");
    fs::write(
        paths.palette_config(),
        "background = \"#101018\"\nforeground = \"#f0f0f0\"\naccent = \"#112233\"\n",
    )
    .expect("write palette.toml");

    let mut driver = boot_driver(&paths);
    let summon_req = Request::Summon {
        target: gary_types::SurfaceAddress::parse("user.theme-probe:popover").expect("addr"),
    }
    .encode_line()
    .expect("encode summon");
    let summon_reply =
        driver.handle_ipc_line(Instant::from_millis(10), WallTime::EPOCH, &summon_req);
    assert!(matches!(
        Response::decode_line(&summon_reply).expect("decode summon"),
        Response::Ok { .. }
    ));
    assert!(driver.check_invariants().is_ok());
    let menu_slot = SlotKey::new(
        PluginId::parse("user.theme-probe").expect("id"),
        PluginKind::Menu,
    );
    drop(driver.drain_overlay_commands());
    drop(driver.take_dirty_overlays());

    let mut rt = Runtime::new(
        DriverView { driver, menu_slot },
        render_driver_views,
        (1440.0, 400.0),
        Env::new(true, 2.0),
    );
    let _ = rt.frame(0.0);
    let initial_texts = dump_texts(&rt);
    assert!(
        initial_texts.iter().any(|t| t == "widget:#112233"),
        "expected initial widget accent, got {initial_texts:?}"
    );
    assert!(
        initial_texts.iter().any(|t| t == "popover:#112233"),
        "expected initial popover accent, got {initial_texts:?}"
    );

    // 1. Live theme preview updates accent AND bar.height via lightweight ThemeApplied path.
    let palette = Palette::default();
    let live_theme =
        Theme::parse_json(r##"{ "colors": { "accent": "#cc33ff" }, "bar": { "height": 42, "paddingX": 10, "background": "glassy", "glassyAlpha": 0.28 } }"##, &palette)
            .expect("live theme");

    let mut cmds = Vec::new();
    let mut dirty = gary_shell::DirtyOverlays::default();
    rt.update(|app, _| {
        app.driver.apply_live_theme(
            live_theme.clone(),
            Instant::from_millis(100),
            WallTime::EPOCH,
        );
        assert!(app.driver.check_invariants().is_ok());
        assert_eq!(app.driver.bar_height_for(&sample_display()), 42.0);
        cmds = app.driver.drain_overlay_commands();
        dirty = app.driver.take_dirty_overlays();
    });
    assert!(dirty.bar_dirty);
    assert!(
        dirty.dirty_surfaces.contains(&SlotKey::new(
            PluginId::parse("user.theme-probe").expect("id"),
            PluginKind::Menu
        )),
        "open menu slot must be marked dirty: {dirty:?}"
    );
    assert!(
        cmds.iter()
            .any(|c| matches!(c, OverlayCommand::SyncBuiltinBar { enabled: true, .. })),
        "bar.height change must emit SyncBuiltinBar, got {cmds:?}"
    );

    let _ = rt.frame(1.0 / 60.0);
    let after_live = dump_texts(&rt);
    assert!(
        after_live.iter().any(|t| t == "widget:#cc33ff"),
        "expected repainted widget accent, got {after_live:?}"
    );
    assert!(
        after_live.iter().any(|t| t == "popover:#cc33ff"),
        "expected repainted popover accent, got {after_live:?}"
    );

    // 2. Request::ApplyTheme via IPC invalidates views and propagates bar.height.
    let req = Request::ApplyTheme {
        theme_json: serde_json::json!({
            "colors": { "accent": "#22aa66" },
            "bar": { "height": 38, "paddingX": 10, "background": "solid", "glassyAlpha": 0.28 }
        })
        .to_string(),
    }
    .encode_line()
    .expect("encode");
    let mut ipc_cmds = Vec::new();
    let mut reply_raw = String::new();
    rt.update(|app, _| {
        reply_raw = app
            .driver
            .handle_ipc_line(Instant::from_millis(200), WallTime::EPOCH, &req);
        assert!(app.driver.check_invariants().is_ok());
        assert_eq!(app.driver.bar_height_for(&sample_display()), 38.0);
        ipc_cmds = app.driver.drain_overlay_commands();
    });
    assert!(matches!(
        Response::decode_line(&reply_raw).expect("decode"),
        Response::Ok { .. }
    ));
    assert!(
        ipc_cmds
            .iter()
            .any(|c| matches!(c, OverlayCommand::SyncBuiltinBar { enabled: true, .. }))
    );

    let _ = rt.frame(2.0 / 60.0);
    let after_ipc = dump_texts(&rt);
    assert!(
        after_ipc.iter().any(|t| t == "widget:#22aa66"),
        "expected IPC-repainted widget accent, got {after_ipc:?}"
    );
    assert!(
        after_ipc.iter().any(|t| t == "popover:#22aa66"),
        "expected IPC-repainted popover accent, got {after_ipc:?}"
    );

    // 3. Plugin console logs drained into paths.log_path (never ~/Library/Logs/gary.log).
    rt.update(|app, _| {
        app.driver
            .flush_capability_commands(Instant::from_millis(210), WallTime::EPOCH);
    });
    let log_text = fs::read_to_string(&paths.log_path).expect("read temp gary.log");
    assert!(
        log_text.contains("[plugin:user.theme-probe/bar-widget] [info] widget-booted"),
        "missing widget console log in:\n{log_text}"
    );
    assert!(
        log_text.contains("[plugin:user.theme-probe/menu] [warn] menu-warning"),
        "missing menu console log in:\n{log_text}"
    );

    cleanup_paths(&paths);
}

#[test]
fn palette_newer_than_theme_wins_colors_and_reload_avoids_double_reload_races() {
    let paths = temp_paths("precedence");
    fs::write(
        paths.theme_config(),
        r##"{
            "colors": { "accent": "#ff0000" },
            "bar": { "height": 36, "paddingX": 14, "background": "solid", "glassyAlpha": 0.25 }
        }"##,
    )
    .expect("write theme.json");
    let theme_file = fs::File::options()
        .write(true)
        .open(paths.theme_config())
        .expect("open theme.json");
    theme_file
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(100))
        .expect("set theme mtime");
    fs::write(
        paths.palette_config(),
        "background = \"#0b0e14\"\nforeground = \"#e6e6e6\"\naccent = \"#00ff88\"\n",
    )
    .expect("write palette.toml");
    let palette_file = fs::File::options()
        .write(true)
        .open(paths.palette_config())
        .expect("open palette.toml");
    palette_file
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(200))
        .expect("set palette mtime");

    let mut driver = boot_driver(&paths);
    let expected_accent = Palette::parse_toml("accent = \"#00ff88\"")
        .expect("palette")
        .get("accent")
        .expect("accent");
    assert_eq!(
        driver.shell().theme().colors.get("accent"),
        Some(&expected_accent)
    );
    assert_eq!(driver.shell().theme().bar.height, 36.0);
    assert_eq!(driver.shell().theme().bar.padding_x, 14.0);

    // Reloading unchanged disk state is a complete no-op (no double reload).
    drop(driver.take_dirty_overlays());
    drop(driver.drain_overlay_commands());
    driver
        .reload_from_disk(Instant::from_millis(100), WallTime::EPOCH)
        .expect("reload noop");
    assert!(!driver.take_dirty_overlays().bar_dirty);
    assert!(driver.drain_overlay_commands().is_empty());

    // Live daemon theme prevents background watcher reload_from_disk from clobbering it.
    let mut daemon_theme = driver.shell().theme().clone();
    let preview_accent = Palette::parse_toml("accent = \"#aa55ff\"")
        .expect("palette")
        .get("accent")
        .expect("accent");
    daemon_theme
        .colors
        .insert("accent".to_owned(), preview_accent);
    driver.apply_live_theme(
        daemon_theme.clone(),
        Instant::from_millis(200),
        WallTime::EPOCH,
    );
    drop(driver.take_dirty_overlays());
    drop(driver.drain_overlay_commands());

    driver
        .reload_from_disk(Instant::from_millis(300), WallTime::EPOCH)
        .expect("reload under daemon theme");
    assert_eq!(driver.shell().theme(), &daemon_theme);
    assert!(!driver.take_dirty_overlays().bar_dirty);
    assert!(driver.drain_overlay_commands().is_empty());

    // Explicit ReloadConfig resets theme authority back to disk (still honoring newer palette.toml).
    let reload_req = Request::ReloadConfig.encode_line().expect("encode");
    let reply = driver.handle_ipc_line(Instant::from_millis(400), WallTime::EPOCH, &reload_req);
    assert!(matches!(
        Response::decode_line(&reply).expect("decode"),
        Response::Ok { .. }
    ));
    assert_eq!(
        driver.shell().theme().colors.get("accent"),
        Some(&expected_accent)
    );
    assert_eq!(driver.shell().theme().bar.height, 36.0);

    cleanup_paths(&paths);
}
