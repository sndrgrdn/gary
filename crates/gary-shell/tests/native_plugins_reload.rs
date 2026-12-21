#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::panic)]

//! End-to-end integration test for `HostEffect::ReloadConfig` via `gary.menu`.

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::GaryPaths;
use gary_protocol::{Request, Response};
use gary_shell::{OverlayCommand, ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    BarSection, DisplayId, DisplayInfo, Instant, Pid, PluginId, Rect, Rgba, SurfaceAddress,
    WallTime,
};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

fn temp_paths(tag: &str) -> GaryPaths {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "gary-native-reload-{tag}-{}-{id}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&root));
    fs::create_dir_all(root.join("config")).expect("mkdir config");
    GaryPaths::under_root(&root)
}

fn click(driver: &mut ShellDriver, target: &str, key: &str, ms: u64) {
    let req = Request::Click {
        target: SurfaceAddress::parse(target).expect("addr"),
        key: key.to_owned(),
    }
    .encode_line()
    .expect("enc");
    let resp = driver.handle_ipc_line(Instant::from_millis(ms), WallTime::EPOCH, &req);
    assert!(matches!(
        Response::decode_line(&resp),
        Ok(Response::Ok { .. })
    ));
}

#[test]
fn reload_config_updates_disk_state_and_handles_preview_and_errors() {
    let paths = temp_paths("effect-reload");
    let shell_cfg = r#"{ "enabled": ["gary.menu"], "bar": { "left": ["gary.menu"] } }"#;
    fs::write(paths.shell_config(), shell_cfg).expect("write shell.json");

    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform: Arc::new(FakePlatform::new()),
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(1006).expect("pid"),
        displays: vec![DisplayInfo {
            id: DisplayId::parse("cg-1").expect("id"),
            index: 0,
            frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
            band: 38.0,
            notch: None,
            refresh_rate: 120,
        }],
        extra_builtins: Vec::new(),
    })
    .expect("boot");

    let menu_id = PluginId::parse("gary.menu").expect("menu id");
    assert!(driver.has_plugin_vm(&menu_id));

    let expected_accent = Rgba::parse_hex("#ff3366").expect("parse accent");
    fs::write(
        paths.theme_config(),
        r##"{ "colors": { "accent": "#ff3366" } }"##,
    )
    .expect("theme");
    drop(driver.drain_overlay_commands());
    click(&mut driver, "builtin.bar", "Gary Menu", 100);
    assert!(
        driver
            .drain_overlay_commands()
            .iter()
            .any(|c| matches!(c, OverlayCommand::MountSurface { .. }))
    );
    click(&mut driver, "gary.menu:main", "Reload Config", 110);
    assert!(
        driver
            .drain_overlay_commands()
            .iter()
            .any(|c| matches!(c, OverlayCommand::ParkSurface { .. }))
    );
    assert_eq!(
        driver.shell().theme().colors.get("accent").copied(),
        Some(expected_accent)
    );

    fs::write(
        paths.shell_config(),
        r#"{ "enabled": ["gary.menu"], "bar": { "right": ["gary.menu"] } }"#,
    )
    .expect("shell");
    click(&mut driver, "builtin.bar", "Gary Menu", 200);
    click(&mut driver, "gary.menu:main", "Reload Config", 210);
    assert_eq!(
        driver.shell().config().bar.get(&BarSection::Right).cloned(),
        Some(vec![menu_id])
    );

    let preview_accent = Rgba::parse_hex("#11cc99").expect("preview");
    let mut preview_theme = driver.shell().theme().clone();
    preview_theme
        .colors
        .insert("accent".to_owned(), preview_accent);
    driver.apply_live_theme_with_preview(
        preview_theme,
        true,
        Instant::from_millis(250),
        WallTime::EPOCH,
    );

    fs::write(paths.shell_config(), "{ invalid json").expect("broken shell");
    click(&mut driver, "builtin.bar", "Gary Menu", 300);
    click(&mut driver, "gary.menu:main", "Reload Config", 310);
    driver.drain_plugin_logs();
    assert!(
        fs::read_to_string(&paths.log_path)
            .expect("logs")
            .contains("reload config:")
    );
    assert_eq!(
        driver.shell().theme().colors.get("accent").copied(),
        Some(preview_accent)
    );

    fs::write(
        paths.shell_config(),
        r#"{ "enabled": ["gary.menu"], "bar": { "right": ["gary.menu"] } }"#,
    )
    .expect("restore shell");
    click(&mut driver, "builtin.bar", "Gary Menu", 400);
    click(&mut driver, "gary.menu:main", "Reload Config", 410);
    assert_eq!(
        driver.shell().theme().colors.get("accent").copied(),
        Some(expected_accent)
    );
    driver.check_invariants().expect("invariants");

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}
