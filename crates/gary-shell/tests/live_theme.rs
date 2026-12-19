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

    drop(rt);
    cleanup_paths(&paths);
}

#[test]
fn palette_newer_than_theme_wins_explicit_keys_and_preview_vs_commit_authority() {
    let paths = temp_paths("precedence");
    fs::write(
        paths.theme_config(),
        r##"{
            "colors": {
                "background": "#222222",
                "accent": "#ff0000",
                "pillBg": "#333333"
            },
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
    fs::write(paths.palette_config(), "accent = \"#00ff88\"\n").expect("write palette.toml");
    let palette_file = fs::File::options()
        .write(true)
        .open(paths.palette_config())
        .expect("open palette.toml");
    palette_file
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(200))
        .expect("set palette mtime");

    let mut driver = boot_driver(&paths);
    let parse_color = |hex: &str| gary_types::Rgba::parse_hex(hex).expect("valid hex");
    assert_eq!(
        driver.shell().theme().colors.get("accent"),
        Some(&parse_color("#00ff88"))
    );
    assert_eq!(
        driver.shell().theme().colors.get("background"),
        Some(&parse_color("#222222"))
    );
    assert_eq!(
        driver.shell().theme().colors.get("pillBg"),
        Some(&parse_color("#333333"))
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

    // Live daemon preview (preview == true) blocks background watcher from clobbering it,
    // while preserving theme.json's bar/font/spacing/radius when the daemon theme uses defaults.
    let preview_theme_raw = r##"background = "#222222"
accent = "#aa55ff"
pillBg = "#333333"
"##;
    let preview_palette = Palette::parse_toml(preview_theme_raw).expect("preview palette");
    let preview_theme = Theme::from_palette(&preview_palette);
    driver.apply_live_theme_with_preview(
        preview_theme,
        true,
        Instant::from_millis(200),
        WallTime::EPOCH,
    );
    assert_eq!(
        driver.shell().theme().colors.get("accent"),
        Some(&parse_color("#aa55ff"))
    );
    assert_eq!(driver.shell().theme().bar.height, 36.0);
    drop(driver.take_dirty_overlays());
    drop(driver.drain_overlay_commands());

    driver
        .reload_from_disk(Instant::from_millis(300), WallTime::EPOCH)
        .expect("reload under daemon preview");
    assert_eq!(
        driver.shell().theme().colors.get("accent"),
        Some(&parse_color("#aa55ff"))
    );
    assert!(!driver.take_dirty_overlays().bar_dirty);
    assert!(driver.drain_overlay_commands().is_empty());

    // Commit (preview == false) releases back to disk authority; matching palette.toml write
    // deduplicates as a no-op while preserving theme.json layout fields.
    let mut committed_theme = driver.shell().theme().clone();
    committed_theme.bar = gary_config::BarTheme::default();
    committed_theme.font = gary_config::FontTheme::default();
    committed_theme.spacing = gary_config::SpacingTheme::default();
    committed_theme.radius = gary_config::RadiusTheme::default();
    committed_theme
        .colors
        .insert("accent".to_owned(), parse_color("#00cc88"));
    driver.apply_live_theme_with_preview(
        committed_theme,
        false,
        Instant::from_millis(350),
        WallTime::EPOCH,
    );
    assert_eq!(
        driver.shell().theme().colors.get("accent"),
        Some(&parse_color("#00cc88"))
    );
    assert_eq!(driver.shell().theme().bar.height, 36.0);

    // Build a palette.toml matching the committed theme colors so disk matches live theme.
    let mut toml_lines = String::new();
    for (k, v) in &driver.shell().theme().colors {
        let hex = format!(
            "#{:02x}{:02x}{:02x}",
            (v.r().clamp(0.0, 1.0) * 255.0).round() as u8,
            (v.g().clamp(0.0, 1.0) * 255.0).round() as u8,
            (v.b().clamp(0.0, 1.0) * 255.0).round() as u8,
        );
        toml_lines.push_str(&format!("{k} = \"{hex}\"\n"));
    }
    fs::write(paths.palette_config(), toml_lines).expect("write committed palette.toml");
    let committed_file = fs::File::options()
        .write(true)
        .open(paths.palette_config())
        .expect("open palette.toml");
    committed_file
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(300))
        .expect("set committed palette mtime");
    drop(driver.take_dirty_overlays());
    drop(driver.drain_overlay_commands());

    driver
        .reload_from_disk(Instant::from_millis(400), WallTime::EPOCH)
        .expect("matching palette reload is noop");
    assert!(!driver.take_dirty_overlays().bar_dirty);
    assert!(driver.drain_overlay_commands().is_empty());

    // Subsequent theme.json edit hot-reloads cleanly now that preview == false released authority.
    fs::write(
        paths.theme_config(),
        r##"{
            "colors": {
                "background": "#222222",
                "accent": "#00cc88",
                "pillBg": "#333333"
            },
            "bar": { "height": 44, "paddingX": 14, "background": "solid", "glassyAlpha": 0.25 }
        }"##,
    )
    .expect("update theme.json");
    let updated_theme_file = fs::File::options()
        .write(true)
        .open(paths.theme_config())
        .expect("open updated theme.json");
    updated_theme_file
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(400))
        .expect("set updated theme mtime");
    driver
        .reload_from_disk(Instant::from_millis(500), WallTime::EPOCH)
        .expect("reload updated theme.json");
    assert_eq!(driver.shell().theme().bar.height, 44.0);
    assert!(driver.take_dirty_overlays().bar_dirty);

    drop(driver);
    cleanup_paths(&paths);
}

#[test]
fn reload_from_disk_updates_bridge_theme_before_booting_new_plugin_vm() {
    let paths = temp_paths("boot-theme-order");
    let plugin_dir = paths.user_plugins_dir().join("user.init-theme");
    fs::create_dir_all(&plugin_dir).expect("mkdir plugin");
    fs::write(
        plugin_dir.join("manifest.json"),
        r#"{
            "schemaVersion": 2,
            "id": "user.init-theme",
            "kinds": ["bar-widget"],
            "entryPoints": { "bar-widget": "widget.tsx" }
        }"#,
    )
    .expect("write manifest");
    fs::write(
        plugin_dir.join("widget.tsx"),
        r#"
const theme = require("@gary/theme");
const bootAccent: string = theme.tokens().accent;
export function getBootAccent() { return bootAccent; }
export function render(view: any) { return <text>{bootAccent}</text>; }
"#,
    )
    .expect("write widget");
    fs::write(paths.shell_config(), r#"{ "enabled": [] }"#).expect("write initial shell.json");
    fs::write(paths.palette_config(), "accent = \"#111111\"\n").expect("write initial palette");

    let mut driver = boot_driver(&paths);

    // Update palette AND enable the plugin in one reload_from_disk call.
    fs::write(paths.palette_config(), "accent = \"#ee44aa\"\n").expect("write updated palette");
    fs::write(
        paths.shell_config(),
        r#"{ "enabled": ["user.init-theme"], "bar": { "left": ["user.init-theme"] } }"#,
    )
    .expect("enable plugin");

    driver
        .reload_from_disk(Instant::from_millis(100), WallTime::EPOCH)
        .expect("reload enabling plugin with new theme");

    let slot = SlotKey::new(
        PluginId::parse("user.init-theme").expect("id"),
        PluginKind::BarWidget,
    );
    assert_eq!(
        driver.call_slot_json(&slot, "getBootAccent", &[]),
        Some(serde_json::json!("#ee44aa")),
        "newly booted VM must observe updated @gary/theme during module init"
    );

    drop(driver);
    cleanup_paths(&paths);
}

#[test]
fn reverting_preview_with_custom_bar_height_restores_disk_baseline() {
    let paths = temp_paths("revert-bar-height");
    fs::write(
        paths.theme_config(),
        r##"{ "colors": { "accent": "#112233" }, "bar": { "height": 36, "paddingX": 14, "background": "solid", "glassyAlpha": 0.25 } }"##,
    )
    .expect("write theme.json");

    let mut driver = boot_driver(&paths);
    assert_eq!(driver.shell().theme().bar.height, 36.0);

    // Preview with non-default bar.height overrides the active bar height.
    let mut preview = Theme::from_palette(&Palette::parse_toml("accent = \"#44aa66\"\n").unwrap());
    preview.bar.height = 46.0;
    driver.apply_live_theme_with_preview(preview, true, Instant::from_millis(50), WallTime::EPOCH);
    assert_eq!(driver.shell().theme().bar.height, 46.0);

    // Reverting to a committed daemon theme with default bar layout restores disk_theme's 36.0.
    let committed = Theme::from_palette(&Palette::parse_toml("accent = \"#112233\"\n").unwrap());
    driver.apply_live_theme_with_preview(
        committed,
        false,
        Instant::from_millis(100),
        WallTime::EPOCH,
    );
    assert_eq!(
        driver.shell().theme().bar.height,
        36.0,
        "revert must restore disk theme bar.height baseline instead of sticking at preview height"
    );

    drop(driver);
    cleanup_paths(&paths);
}
