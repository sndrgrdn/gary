#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use gary_config::{GaryPaths, Palette, Theme};
use gary_plugin_sdk::{
    CapabilityName, Effect, GaryPlugin, Input, InvariantViolation, Label, MenuBarItem, Never,
    PluginPresence, Runtime, Surface, Tone, Topics, Ui, manifest_for,
};
use gary_protocol::{Request, Response};
use gary_shell::headless::linear_color_to_hex;
use gary_shell::{BuiltinPlugin, OverlayCommand, ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    DisplayId, DisplayInfo, Instant, Pid, PluginId, PluginKind, Rect, SlotKey, WallTime,
};
use rune::{Cx, El, Env, Runtime as RuneRuntime, col};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_paths(label: &str) -> GaryPaths {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "gary-live-theme-{label}-{}-{n}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&root));
    fs::create_dir_all(root.join("config")).expect("mkdir config");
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

struct ThemeProbe;

impl GaryPlugin for ThemeProbe {
    type State = ();
    type Event = ();
    type Timer = Never;

    const ID: &'static str = "test.theme-probe";
    const NAME: &'static str = "Theme Probe";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [gary_plugin_sdk::TopicCapability] = &[];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        ((), vec![Effect::LogInfo("probe-booted".to_owned())])
    }

    fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
        Ok(())
    }

    fn step(
        state: Self::State,
        _input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        (state, Vec::new())
    }

    fn render(_state: &Self::State, surface: Surface, _topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                ui.menu_bar_item(MenuBarItem::new("Probe"), |ui| {
                    ui.label(Label::new("widget-accent").tone(Tone::Accent));
                });
            }
            Surface::Panel => {
                ui.panel(240.0, |ui| {
                    ui.label(Label::new("popover-accent").tone(Tone::Accent));
                });
            }
            Surface::Osd => {}
        }
    }
}

fn theme_probe_builtin() -> BuiltinPlugin {
    BuiltinPlugin {
        manifest: manifest_for::<ThemeProbe>().expect("manifest"),
        instantiate: || Ok(Box::new(Runtime::<ThemeProbe>::new_slot()?)),
    }
}

fn boot_driver(paths: &GaryPaths, extra_builtins: Vec<BuiltinPlugin>) -> ShellDriver {
    ShellDriver::boot(ShellDriverConfig {
        platform: Arc::new(FakePlatform::default()),
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(4242).expect("pid"),
        displays: vec![sample_display()],
        extra_builtins,
    })
    .expect("boot driver")
}

struct DriverView {
    driver: ShellDriver,
    panel_slot: SlotKey,
}

fn render_driver_views(app: &DriverView, cx: &mut Cx<DriverView>) -> El {
    col()
        .w_full()
        .h_full()
        .child(app.driver.render_bar(0, cx))
        .child(app.driver.render_surface(&app.panel_slot, "main", cx))
}

fn text_hex(rt: &RuneRuntime<DriverView>, needle: &str) -> Option<String> {
    rt.elements()
        .iter()
        .find(|info| info.text.as_deref() == Some(needle))
        .and_then(|info| info.text_color)
        .map(linear_color_to_hex)
}

#[test]
fn apply_live_theme_and_ipc_apply_theme_repaint_bar_widgets_popovers_and_height() {
    let paths = temp_paths("repaint");
    fs::write(
        paths.shell_config(),
        r#"{
            "enabled": ["test.theme-probe"],
            "bar": { "left": ["test.theme-probe"] }
        }"#,
    )
    .expect("write shell.json");
    fs::write(
        paths.palette_config(),
        "background = \"#101018\"\nforeground = \"#f0f0f0\"\naccent = \"#112233\"\n",
    )
    .expect("write palette.toml");

    let mut driver = boot_driver(&paths, vec![theme_probe_builtin()]);
    let summon_req = Request::Summon {
        target: gary_types::SurfaceAddress::parse("test.theme-probe:main").expect("addr"),
    }
    .encode_line()
    .expect("encode summon");
    let summon_reply =
        driver.handle_ipc_line(Instant::from_millis(10), WallTime::EPOCH, &summon_req);
    assert!(matches!(
        Response::decode_line(&summon_reply).expect("decode summon"),
        Response::Ok { .. }
    ));
    driver.check_invariants().expect("invariants");
    let panel_slot = SlotKey::new(
        PluginId::parse("test.theme-probe").expect("id"),
        PluginKind::Panel,
    );
    drop(driver.drain_overlay_commands());
    drop(driver.take_dirty_overlays());

    let mut rt = RuneRuntime::new(
        DriverView { driver, panel_slot },
        render_driver_views,
        (1440.0, 400.0),
        Env::new(true, 2.0),
    );
    let _ = rt.frame(0.0);
    assert_eq!(
        text_hex(&rt, "widget-accent").as_deref(),
        Some("#112233"),
        "expected initial widget accent"
    );
    assert_eq!(
        text_hex(&rt, "popover-accent").as_deref(),
        Some("#112233"),
        "expected initial popover accent"
    );

    let palette = Palette::default();
    let live_theme = Theme::parse_json(
        r##"{ "colors": { "accent": "#cc33ff" }, "bar": { "height": 42, "paddingX": 10, "background": "glassy", "glassyAlpha": 0.28 } }"##,
        &palette,
    )
    .expect("live theme");

    let mut cmds = Vec::new();
    let mut dirty = gary_shell::DirtyOverlays::default();
    rt.update(|app, _| {
        app.driver.apply_live_theme(
            live_theme.clone(),
            Instant::from_millis(100),
            WallTime::EPOCH,
        );
        app.driver.check_invariants().expect("invariants");
        assert_eq!(app.driver.bar_height_for(&sample_display()), 42.0);
        cmds = app.driver.drain_overlay_commands();
        dirty = app.driver.take_dirty_overlays();
    });
    assert!(dirty.bar_dirty);
    assert!(
        dirty.dirty_surfaces.contains(&SlotKey::new(
            PluginId::parse("test.theme-probe").expect("id"),
            PluginKind::Panel
        )),
        "open panel slot must be marked dirty: {dirty:?}"
    );
    assert!(
        cmds.iter()
            .any(|c| matches!(c, OverlayCommand::SyncBuiltinBar { enabled: true, .. })),
        "bar.height change must emit SyncBuiltinBar, got {cmds:?}"
    );

    let _ = rt.frame(1.0 / 60.0);
    rt.settle_all();
    let _ = rt.frame(2.0 / 60.0);
    assert_eq!(text_hex(&rt, "widget-accent").as_deref(), Some("#cc33ff"));
    assert_eq!(text_hex(&rt, "popover-accent").as_deref(), Some("#cc33ff"));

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
        app.driver.check_invariants().expect("invariants");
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

    let _ = rt.frame(3.0 / 60.0);
    rt.settle_all();
    let _ = rt.frame(4.0 / 60.0);
    assert_eq!(text_hex(&rt, "widget-accent").as_deref(), Some("#22aa66"));
    assert_eq!(text_hex(&rt, "popover-accent").as_deref(), Some("#22aa66"));

    rt.update(|app, _| {
        app.driver
            .flush_plugin_events(Instant::from_millis(210), WallTime::EPOCH);
    });
    let log_text = fs::read_to_string(&paths.log_path).expect("read temp gary.log");
    assert!(
        log_text.contains("[plugin:test.theme-probe/bar-widget] [info] probe-booted"),
        "missing boot log in:\n{log_text}"
    );
    assert!(
        log_text.contains("[plugin:test.theme-probe/panel] [info] probe-booted"),
        "missing panel boot log in:\n{log_text}"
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

    let mut driver = boot_driver(&paths, Vec::new());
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

    drop(driver.take_dirty_overlays());
    drop(driver.drain_overlay_commands());
    driver
        .reload_from_disk(Instant::from_millis(100), WallTime::EPOCH)
        .expect("reload noop");
    assert!(!driver.take_dirty_overlays().bar_dirty);
    assert!(driver.drain_overlay_commands().is_empty());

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
fn reverting_preview_with_custom_bar_height_restores_disk_baseline() {
    let paths = temp_paths("revert-bar-height");
    fs::write(
        paths.theme_config(),
        r##"{ "colors": { "accent": "#112233" }, "bar": { "height": 36, "paddingX": 14, "background": "solid", "glassyAlpha": 0.25 } }"##,
    )
    .expect("write theme.json");

    let mut driver = boot_driver(&paths, Vec::new());
    assert_eq!(driver.shell().theme().bar.height, 36.0);

    let mut preview =
        Theme::from_palette(&Palette::parse_toml("accent = \"#44aa66\"\n").expect("palette"));
    preview.bar.height = 46.0;
    driver.apply_live_theme_with_preview(preview, true, Instant::from_millis(50), WallTime::EPOCH);
    assert_eq!(driver.shell().theme().bar.height, 46.0);

    let committed =
        Theme::from_palette(&Palette::parse_toml("accent = \"#112233\"\n").expect("palette"));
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
