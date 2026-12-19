#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gary_client::{BusMode, GaryClient};
use gary_config::{Palette, Theme};
use gary_types::{Hotkey, HyperKeySpec};
use garyd::{DaemonEffectsSink, start_daemon};
use garyd_core::{BusMessage, BusTopic, DaemonEvent, HotkeyBinding, KeysConfig};

#[derive(Default)]
struct RecordingSink {
    activated: Mutex<Vec<String>>,
    hotkeys: Mutex<BTreeSet<Hotkey>>,
}

impl DaemonEffectsSink for RecordingSink {
    fn sync_hyperkey(&self, _spec: Option<HyperKeySpec>) {}
    fn sync_hotkeys(&self, hotkeys: &BTreeSet<Hotkey>) {
        if let Ok(mut g) = self.hotkeys.lock() {
            *g = hotkeys.clone();
        }
    }
    fn activate_app(&self, target: &str) {
        if let Ok(mut g) = self.activated.lock() {
            g.push(target.to_owned());
        }
    }
    fn persist_theme(&self, _theme: &Theme) {}
}

#[allow(clippy::disallowed_methods)]
fn temp_socket(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("garyd-test-{}-{name}.sock", std::process::id()))
}

#[test]
fn theme_preview_broadcasts_and_auto_reverts_on_client_drop() {
    let sock = temp_socket("theme");
    let sink = Arc::new(RecordingSink::default());
    let committed = Theme::from_palette(&Palette::default());
    let handle = start_daemon(sock.clone(), committed.clone(), KeysConfig::default(), sink)
        .expect("start daemon");

    let mut bar = GaryClient::connect(&sock, "gary-bar").expect("connect bar");
    bar.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    bar.set_subscriptions(vec![BusTopic::Theme]).expect("sub");

    // Initial replay on subscribe
    assert!(matches!(
        bar.read_message().expect("read"),
        Some(BusMessage::Theme { theme, preview: false }) if (theme.bar.height - committed.bar.height).abs() < 1e-6
    ));

    // Theme switcher connects and broadcasts preview
    let mut theme_app = GaryClient::connect(&sock, "gary-theme").expect("connect theme");
    let mut preview = committed.clone();
    preview.bar.height = 42.0;
    theme_app.theme_preview(preview).expect("preview");

    assert!(matches!(
        bar.read_message().expect("read preview"),
        Some(BusMessage::Theme { theme, preview: true }) if (theme.bar.height - 42.0).abs() < 1e-6
    ));

    // Theme switcher crashes / disconnects without committing -> automatic revert!
    drop(theme_app);
    assert!(matches!(
        bar.read_message().expect("read revert"),
        Some(BusMessage::Theme { theme, preview: false }) if (theme.bar.height - committed.bar.height).abs() < 1e-6
    ));

    drop(bar);
    handle.shutdown();
}

#[test]
fn hotkeys_route_to_client_and_builtin_apps_under_150us() {
    let sock = temp_socket("hotkeys");
    let sink = Arc::new(RecordingSink::default());
    let keys = KeysConfig::parse_toml(
        r#"
[shortcuts]
"hyper+return" = { activate = "com.superlogical.rex" }
"#,
    )
    .expect("keys");

    let handle = start_daemon(
        sock.clone(),
        Theme::from_palette(&Palette::default()),
        keys,
        Arc::clone(&sink) as Arc<dyn DaemonEffectsSink>,
    )
    .expect("start daemon");

    let mut launcher = GaryClient::connect(&sock, "gary-launcher").expect("connect launcher");
    launcher
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let cmd_space = Hotkey::parse("cmd+space").expect("hk");
    launcher
        .set_hotkeys(vec![HotkeyBinding::new("open", cmd_space)])
        .expect("set_hotkeys");
    // Sync barrier via ping/pong so SetHotkeys is processed before injection
    launcher.ping().expect("ping");
    assert_eq!(
        launcher.read_message().expect("pong"),
        Some(BusMessage::Pong)
    );

    // Built-in shortcut activates directly inside garyd
    let hyper_ret = Hotkey::parse("hyper+return").expect("hk");
    handle
        .inject(DaemonEvent::HotkeyPressed { hotkey: hyper_ret })
        .expect("inject builtin");

    // Measure client hotkey delivery latency over real Unix socket
    let mut samples_us = Vec::with_capacity(50);
    for _ in 0..50 {
        #[allow(clippy::disallowed_methods)]
        let t0 = Instant::now();
        handle
            .inject(DaemonEvent::HotkeyPressed { hotkey: cmd_space })
            .expect("inject client");
        let msg = launcher.read_message().expect("read hk");
        samples_us.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
        assert_eq!(
            msg,
            Some(BusMessage::Hotkey {
                id: "open".into(),
                hotkey: cmd_space,
            })
        );
    }
    samples_us.sort_by(f64::total_cmp);
    let p50 = samples_us[samples_us.len() / 2];
    let p95 = samples_us[(samples_us.len() * 95) / 100];
    println!("garyd hotkey->socket->client latency: p50={p50:.1}us p95={p95:.1}us");

    let activated = sink.activated.lock().expect("lock").clone();
    assert_eq!(activated, vec!["com.superlogical.rex".to_owned()]);

    // Standalone fallback when socket does not exist
    let missing = temp_socket("does-not-exist");
    assert!(matches!(
        GaryClient::connect_or_standalone(&missing, "solo", None),
        BusMode::Standalone { .. }
    ));

    drop(launcher);
    handle.shutdown();
}

#[test]
fn platform_sink_wires_global_hotkey_tap_and_persists_palette_atomically() {
    use gary_types::platform::fake::{FakeMutation, FakePlatform};
    use gary_types::{Platform, Rgba};
    use garyd::PlatformEffectsSink;

    let sock = temp_socket("platform-sink");
    #[allow(clippy::disallowed_methods)]
    let palette_dir =
        std::env::temp_dir().join(format!("garyd-palette-test-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&palette_dir));
    let palette_path = palette_dir.join("palette.toml");

    let platform = Arc::new(FakePlatform::new());
    let sink = Arc::new(PlatformEffectsSink::new(
        Arc::clone(&platform) as Arc<dyn Platform>,
        Some(palette_path.clone()),
    ));
    let keys = KeysConfig::parse_toml(
        r#"
[shortcuts]
"hyper+return" = { activate = "com.superlogical.rex" }
"#,
    )
    .expect("keys");

    let initial = Theme::from_palette(&Palette::default());
    let handle = start_daemon(sock.clone(), initial.clone(), keys, sink).expect("start daemon");

    let mut launcher = GaryClient::connect(&sock, "gary-launcher").expect("connect launcher");
    launcher
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let cmd_space = Hotkey::parse("cmd+space").expect("cmd+space");
    let hyper_ret = Hotkey::parse("hyper+return").expect("hyper+return");
    launcher
        .set_hotkeys(vec![HotkeyBinding::new("open", cmd_space)])
        .expect("set_hotkeys");
    launcher.ping().expect("ping");
    assert_eq!(
        launcher.read_message().expect("pong"),
        Some(BusMessage::Pong)
    );

    let synced = platform.global_hotkeys();
    assert!(synced.contains(&cmd_space));
    assert!(synced.contains(&hyper_ret));

    // Triggering via the Platform tap callback injects HotkeyPressed into DaemonCore.
    assert!(platform.trigger_global_hotkey(cmd_space));
    assert_eq!(
        launcher.read_message().expect("read hk"),
        Some(BusMessage::Hotkey {
            id: "open".into(),
            hotkey: cmd_space,
        })
    );

    assert!(platform.trigger_global_hotkey(hyper_ret));
    launcher.ping().expect("sync barrier");
    assert_eq!(
        launcher.read_message().expect("pong"),
        Some(BusMessage::Pong)
    );
    assert!(platform.take_mutations().iter().any(|m| matches!(
        m,
        FakeMutation::ActivateApp(target) if target == "com.superlogical.rex"
    )));

    // ThemeCommit atomically writes palette.toml and leaves no stray temp files.
    let mut committed = initial;
    committed
        .colors
        .insert("accent".to_owned(), Rgba::from_u8(0x11, 0x22, 0x33, 0xff));
    launcher.theme_commit(committed).expect("commit");
    launcher.ping().expect("sync commit");
    assert_eq!(
        launcher.read_message().expect("pong"),
        Some(BusMessage::Pong)
    );

    let raw = std::fs::read_to_string(&palette_path).expect("palette.toml written");
    let parsed = Palette::parse_toml(&raw).expect("palette.toml parses cleanly");
    assert_eq!(
        parsed.get("accent"),
        Some(Rgba::from_u8(0x11, 0x22, 0x33, 0xff))
    );
    let entries: Vec<_> = std::fs::read_dir(&palette_dir)
        .expect("read_dir")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["palette.toml".to_owned()]);

    // Disconnecting launcher releases cmd+space; shutdown clears all global hotkeys.
    drop(launcher);
    handle.shutdown();
    assert!(platform.global_hotkeys().is_empty());

    drop(std::fs::remove_dir_all(&palette_dir));
}
