#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::fs;
use std::hint::black_box;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant as StdInstant;

use gary_config::GaryPaths;
use gary_core::Event;
use gary_shell::{ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::FakePlatform;
use gary_types::{DisplayId, DisplayInfo, Hotkey, Instant, Pid, Platform, Rect, WallTime};

#[allow(clippy::disallowed_methods)]
fn temp_root() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gary-hotkey-bench-{}", std::process::id()));
    drop(fs::remove_dir_all(&dir));
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
#[ignore = "run explicitly with --release -- --ignored --nocapture"]
#[allow(clippy::disallowed_methods)]
fn bench_app_shortcuts_end_to_end_dispatch() {
    let root = temp_root();
    let paths = GaryPaths::under_root(&root);
    let plugin_dir = paths.user_plugins_dir().join("sndrgrdn.app-shortcuts");
    fs::create_dir_all(&plugin_dir).expect("mkdir plugin");

    fs::write(
        plugin_dir.join("manifest.json"),
        r#"{
  "schemaVersion": 2,
  "id": "sndrgrdn.app-shortcuts",
  "name": "App Shortcuts",
  "kinds": ["service"],
  "entryPoints": { "service": "service.ts" },
  "uses": { "service": ["hotkeys", "apps"] }
}"#,
    )
    .expect("write manifest");

    fs::write(
        plugin_dir.join("service.ts"),
        r#"
const config = require("@gary/config");
const hotkeys = require("@gary/hotkeys");
const apps = require("@gary/apps");
const shortcuts = config.get("shortcuts") || {};
for (const keys of Object.keys(shortcuts)) {
  hotkeys.register(keys, keys);
}
export function onHotkey(id) {
  const target = shortcuts[id];
  if (!target) return;
  apps.activate(target);
}
"#,
    )
    .expect("write service.ts");

    fs::create_dir_all(&paths.config_dir).expect("mkdir config");
    fs::write(
        paths.shell_config(),
        r#"{
  "enabled": ["sndrgrdn.app-shortcuts"],
  "settings": {
    "sndrgrdn.app-shortcuts": {
      "shortcuts": {
        "hyper+return": "com.superlogical.rex",
        "hyper+shift+return": "net.imput.helium"
      }
    }
  }
}"#,
    )
    .expect("write shell.json");

    let display = DisplayInfo {
        id: DisplayId::parse("display-0").expect("id"),
        index: 0,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: gary_types::NotchRange::new(660.0, 852.0),
        refresh_rate: 120,
    };
    let fake = Arc::new(FakePlatform::new());
    fake.set_displays(vec![display.clone()]);
    let platform: Arc<dyn Platform> = fake;

    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: false,
        paths,
        own_pid: Pid::new(9999).expect("pid"),
        displays: vec![display],
    })
    .expect("boot driver");
    driver.flush_capability_commands(
        Instant::from_millis(1),
        WallTime::from_micros(1_700_000_000_000_000),
    );

    let hk = Hotkey::parse("hyper+return").expect("valid hotkey");

    for i in 0..50u64 {
        driver.dispatch(
            Instant::from_millis(10 + i),
            WallTime::from_micros(1_700_000_000_000_000),
            Event::HotkeyPressed { hotkey: hk },
        );
    }

    let iters = 500;
    let mut samples = Vec::with_capacity(iters);
    for i in 0..iters {
        let t0 = StdInstant::now();
        driver.dispatch(
            Instant::from_millis(100 + i as u64),
            WallTime::from_micros(1_700_000_000_000_000),
            Event::HotkeyPressed { hotkey: hk },
        );
        black_box(());
        samples.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
    }
    samples.sort_by(f64::total_cmp);
    let p50 = samples[samples.len() / 2];
    let p95 = samples[(samples.len() * 95) / 100];

    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "shell_driver_hotkey_to_activate_us": { "p50": p50, "p95": p95 },
        }))
        .unwrap_or_default()
    );

    drop(fs::remove_dir_all(&root));
}
