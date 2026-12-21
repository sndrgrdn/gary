#![forbid(unsafe_code)]
#![allow(clippy::disallowed_methods)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant as StdInstant};

use gary_client::GaryClient;
use gary_config::{GaryPaths, Palette, Theme};
use gary_shell::{DaemonBridge, DaemonBridgeMode, ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    DisplayId, DisplayInfo, Hotkey, HyperKeySpec, Instant, Pid, Rect, Rgba, WallTime,
};
use garyd::{DaemonEffectsSink, start_daemon};
use garyd_core::{BusMessage, BusTopic, DisplayInsets, KeysConfig};

static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let seq = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "gary-shell-bridge-{}-{label}-{seq}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&dir));
    assert!(fs::create_dir_all(&dir).is_ok());
    dir
}

#[derive(Default)]
struct RecordingSink {
    persisted: Mutex<Vec<Theme>>,
}

impl DaemonEffectsSink for RecordingSink {
    fn sync_hyperkey(&self, _spec: Option<HyperKeySpec>) -> Result<(), String> {
        Ok(())
    }
    fn sync_hotkeys(&self, _hotkeys: &BTreeSet<Hotkey>) -> Result<(), String> {
        Ok(())
    }
    fn activate_app(&self, _target: &str) {}
    fn persist_theme(&self, theme: &Theme) {
        if let Ok(mut guard) = self.persisted.lock() {
            guard.push(theme.clone());
        }
    }
}

fn themed_with_accent(hex: &str) -> Theme {
    let palette = Palette::parse_toml(&format!("accent = \"{hex}\"\n")).unwrap_or_default();
    Theme::from_palette(&palette)
}

#[test]
fn daemon_bridge_receives_live_theme_previews_reverts_and_commits_with_zero_disk_writes() {
    let dir = temp_dir("theme-bus");
    let sock = dir.join("garyd.sock");
    let palette_path = dir.join("palette.toml");

    let initial = themed_with_accent("#112233");
    let preview_a = themed_with_accent("#ff5500");
    let committed = themed_with_accent("#22cc88");

    let sink = Arc::new(RecordingSink::default());
    let _daemon = start_daemon(
        sock.clone(),
        initial.clone(),
        KeysConfig::default(),
        Arc::clone(&sink) as Arc<dyn DaemonEffectsSink>,
    )
    .expect("start in-process garyd");

    let (tx, rx) = mpsc::channel::<(Theme, bool)>();
    let bridge =
        DaemonBridge::connect_or_standalone(&sock, Some(&palette_path), move |theme, p| {
            drop(tx.send((theme, p)));
        });
    assert_eq!(bridge.mode(), DaemonBridgeMode::Connected);
    assert!(bridge.is_connected());
    assert!(bridge.standalone_theme().is_none());

    let (first_theme, first_preview) = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("initial theme pushed on subscribe");
    assert_eq!(first_theme, initial);
    assert!(!first_preview);

    // 1. Live preview: received immediately with preview=true and zero disk writes.
    let mut theme_client = GaryClient::connect(&sock, "gary-theme").expect("connect theme client");
    theme_client
        .theme_preview(preview_a.clone())
        .expect("send preview");
    let (got_preview, is_preview) = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("preview received");
    assert_eq!(got_preview, preview_a);
    assert!(is_preview);
    assert!(sink.persisted.lock().expect("lock").is_empty());
    assert!(!palette_path.exists());

    // 2. Explicit revert restores initial theme with preview=false and zero disk writes.
    theme_client.theme_revert().expect("send revert");
    let (got_revert, is_preview) = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("revert received");
    assert_eq!(got_revert, initial);
    assert!(!is_preview);
    assert!(sink.persisted.lock().expect("lock").is_empty());

    // 3. Preview followed by owner disconnect automatically reverts.
    theme_client
        .theme_preview(preview_a.clone())
        .expect("send second preview");
    let (got_preview2, is_preview2) = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("second preview received");
    assert_eq!(got_preview2, preview_a);
    assert!(is_preview2);
    drop(theme_client);

    let (got_auto_revert, is_auto_preview) = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("auto-revert on owner disconnect");
    assert_eq!(got_auto_revert, initial);
    assert!(!is_auto_preview);

    // 4. Commit persists and broadcasts with preview=false.
    let mut committer = GaryClient::connect(&sock, "gary-theme-commit").expect("connect committer");
    committer
        .theme_commit(committed.clone())
        .expect("send commit");
    let (got_commit, is_commit_preview) = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("commit received");
    assert_eq!(got_commit, committed);
    assert!(!is_commit_preview);

    drop(bridge);
    drop(_daemon);
    assert_eq!(
        sink.persisted.lock().expect("lock").as_slice(),
        &[committed]
    );
    drop(fs::remove_dir_all(&dir));
}

#[test]
fn daemon_bridge_publishes_and_clears_display_insets() {
    let dir = temp_dir("insets-bus");
    let sock = dir.join("garyd.sock");
    let sink = Arc::new(RecordingSink::default());
    let _daemon = start_daemon(
        sock.clone(),
        Theme::from_palette(&Palette::default()),
        KeysConfig::default(),
        sink,
    )
    .expect("start in-process garyd");

    let mut wm = GaryClient::connect(&sock, "gary-wm").expect("connect wm");
    wm.set_subscriptions(vec![BusTopic::Insets])
        .expect("subscribe insets");
    wm.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set timeout");
    let initial_msg = wm.read_message().expect("read initial insets");
    assert_eq!(
        initial_msg,
        Some(BusMessage::Insets {
            insets: BTreeMap::new(),
        })
    );

    let reader_alive = Arc::new(());
    let reader_marker = Arc::clone(&reader_alive);
    let mut bridge = DaemonBridge::connect_or_standalone(&sock, None, move |_, _| {
        let _keep = &reader_marker;
    });
    assert!(bridge.is_connected());
    assert_eq!(Arc::strong_count(&reader_alive), 2);

    let d1 = DisplayId::parse("cg-1").expect("display id");
    let d2 = DisplayId::parse("cg-2").expect("display id");
    let mut insets = BTreeMap::new();
    insets.insert(
        d1.clone(),
        DisplayInsets {
            top: 32.0,
            bottom: 0.0,
            left: 0.0,
            right: 0.0,
        },
    );
    insets.insert(
        d2,
        DisplayInsets {
            top: 36.0,
            bottom: 48.0,
            left: 0.0,
            right: 0.0,
        },
    );

    bridge.update_insets(insets.clone());
    // Duplicate update is deduplicated locally.
    bridge.update_insets(insets.clone());

    let msg = wm.read_message().expect("read published insets");
    assert_eq!(
        msg,
        Some(BusMessage::Insets {
            insets: insets.clone(),
        })
    );

    // Dropping the bridge shuts down the single socket, joins both threads, and clears insets.
    drop(bridge);
    assert_eq!(Arc::strong_count(&reader_alive), 1);
    let cleared = wm.read_message().expect("read cleared insets on drop");
    assert_eq!(
        cleared,
        Some(BusMessage::Insets {
            insets: BTreeMap::new(),
        })
    );

    drop(wm);
    drop(_daemon);
    drop(fs::remove_dir_all(&dir));
}

#[allow(clippy::panic)]
fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) {
    let deadline = StdInstant::now() + timeout;
    while StdInstant::now() < deadline {
        if pred() {
            return;
        }
        thread::sleep(Duration::from_millis(15));
    }
    panic!("condition not met within {timeout:?}");
}

#[test]
fn daemon_bridge_standalone_stays_standalone_without_socket_activity() {
    let theme = themed_with_accent("#abcdef");
    let mut bridge = DaemonBridge::standalone(theme.clone());
    assert_eq!(bridge.mode(), DaemonBridgeMode::Standalone);
    assert!(!bridge.is_connected());
    assert_eq!(bridge.standalone_theme(), Some(&theme));
    assert!(bridge.check_invariants().is_ok());

    let mut insets = BTreeMap::new();
    insets.insert(
        DisplayId::parse("cg-1").expect("display id"),
        DisplayInsets {
            top: 32.0,
            bottom: 0.0,
            left: 0.0,
            right: 0.0,
        },
    );
    bridge.update_insets(insets);
    bridge.clear_insets();
    assert_eq!(bridge.mode(), DaemonBridgeMode::Standalone);
}

#[test]
fn daemon_bridge_reconnects_when_daemon_starts_late_and_flushes_cached_insets() {
    let dir = temp_dir("late-start");
    let sock = dir.join("garyd.sock");
    let palette_path = dir.join("palette.toml");
    fs::write(&palette_path, "accent = \"#abcdef\"\n").expect("write palette");

    let (tx, rx) = mpsc::channel::<(Theme, bool)>();
    let mut bridge =
        DaemonBridge::connect_or_standalone(&sock, Some(&palette_path), move |theme, preview| {
            drop(tx.send((theme, preview)));
        });
    assert_eq!(bridge.mode(), DaemonBridgeMode::Reconnecting);
    assert!(!bridge.is_connected());
    assert!(bridge.check_invariants().is_ok());
    let fallback = bridge
        .standalone_theme()
        .expect("fallback theme available while reconnecting");
    assert_eq!(
        fallback.colors.get("accent").copied(),
        Some(Rgba::parse_hex("#abcdef").expect("hex"))
    );

    let mut insets = BTreeMap::new();
    insets.insert(
        DisplayId::parse("cg-1").expect("display id"),
        DisplayInsets {
            top: 34.0,
            bottom: 0.0,
            left: 0.0,
            right: 0.0,
        },
    );
    bridge.update_insets(insets.clone());

    let daemon_theme = themed_with_accent("#11aa66");
    let daemon = start_daemon(
        sock.clone(),
        daemon_theme.clone(),
        KeysConfig::default(),
        Arc::new(RecordingSink::default()) as Arc<dyn DaemonEffectsSink>,
    )
    .expect("start delayed garyd");

    wait_until(Duration::from_secs(2), || bridge.is_connected());
    assert_eq!(bridge.mode(), DaemonBridgeMode::Connected);
    assert!(bridge.standalone_theme().is_none());

    let (got_theme, is_preview) = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("initial theme after late connect");
    assert_eq!(got_theme, daemon_theme);
    assert!(!is_preview);

    let mut wm = GaryClient::connect(&sock, "gary-wm").expect("connect wm");
    wm.set_subscriptions(vec![BusTopic::Insets])
        .expect("subscribe insets");
    wm.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set timeout");
    wait_until(Duration::from_secs(2), || {
        matches!(
            wm.read_message(),
            Ok(Some(BusMessage::Insets { insets: ref got })) if got == &insets
        )
    });

    let drop_start = StdInstant::now();
    drop(bridge);
    assert!(drop_start.elapsed() < Duration::from_secs(1));

    drop(wm);
    drop(daemon);
    drop(fs::remove_dir_all(&dir));
}

#[test]
fn daemon_bridge_survives_garyd_restart_tracks_liveness_and_resends_cached_insets() {
    let dir = temp_dir("restart-insets");
    let sock = dir.join("garyd.sock");

    let theme_v1 = themed_with_accent("#224466");
    let theme_v2 = themed_with_accent("#ee7733");
    let daemon1 = start_daemon(
        sock.clone(),
        theme_v1.clone(),
        KeysConfig::default(),
        Arc::new(RecordingSink::default()) as Arc<dyn DaemonEffectsSink>,
    )
    .expect("start garyd v1");

    let (tx, rx) = mpsc::channel::<(Theme, bool)>();
    let mut bridge = DaemonBridge::connect_or_standalone(&sock, None, move |theme, preview| {
        drop(tx.send((theme, preview)));
    });
    assert_eq!(bridge.mode(), DaemonBridgeMode::Connected);
    assert!(bridge.is_connected());
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).expect("theme v1"),
        (theme_v1, false)
    );

    let mut insets = BTreeMap::new();
    insets.insert(
        DisplayId::parse("cg-1").expect("display id"),
        DisplayInsets {
            top: 38.0,
            bottom: 0.0,
            left: 0.0,
            right: 0.0,
        },
    );
    bridge.update_insets(insets.clone());

    let mut wm1 = GaryClient::connect(&sock, "gary-wm-1").expect("connect wm1");
    wm1.set_subscriptions(vec![BusTopic::Insets])
        .expect("subscribe insets v1");
    wm1.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set timeout");
    wait_until(Duration::from_secs(2), || {
        matches!(
            wm1.read_message(),
            Ok(Some(BusMessage::Insets { insets: ref got })) if got == &insets
        )
    });

    // Shut down garyd v1: bridge must immediately notice disconnect and report !is_connected().
    drop(wm1);
    daemon1.shutdown();
    wait_until(Duration::from_secs(2), || !bridge.is_connected());
    assert!(matches!(
        bridge.mode(),
        DaemonBridgeMode::Reconnecting | DaemonBridgeMode::Connecting
    ));
    assert!(bridge.check_invariants().is_ok());

    // Start garyd v2 on the same socket path.
    let daemon2 = start_daemon(
        sock.clone(),
        theme_v2.clone(),
        KeysConfig::default(),
        Arc::new(RecordingSink::default()) as Arc<dyn DaemonEffectsSink>,
    )
    .expect("start garyd v2");

    wait_until(Duration::from_secs(2), || bridge.is_connected());
    assert_eq!(bridge.mode(), DaemonBridgeMode::Connected);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).expect("theme v2"),
        (theme_v2, false)
    );

    // Without calling update_insets again, cached insets are re-sent to garyd v2 automatically.
    let mut wm2 = GaryClient::connect(&sock, "gary-wm-2").expect("connect wm2");
    wm2.set_subscriptions(vec![BusTopic::Insets])
        .expect("subscribe insets v2");
    wm2.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set timeout");
    wait_until(Duration::from_secs(2), || {
        matches!(
            wm2.read_message(),
            Ok(Some(BusMessage::Insets { insets: ref got })) if got == &insets
        )
    });

    let drop_start = StdInstant::now();
    drop(bridge);
    assert!(drop_start.elapsed() < Duration::from_secs(1));

    drop(wm2);
    daemon2.shutdown();
    drop(fs::remove_dir_all(&dir));
}

#[test]
fn shell_driver_apply_live_theme_updates_in_memory_without_disk_writes() {
    let dir = temp_dir("driver-live-theme");
    let paths = GaryPaths::under_root(&dir);
    let platform = Arc::new(FakePlatform::default());
    let display = DisplayInfo {
        id: DisplayId::parse("cg-1").expect("display id"),
        index: 0,
        frame: Rect::new(0.0, 0.0, 1728.0, 1117.0),
        band: 32.0,
        notch: None,
        refresh_rate: 120,
    };

    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(42).expect("pid"),
        displays: vec![display],
        extra_builtins: Vec::new(),
    })
    .expect("boot driver");

    let _initial_dirty = driver.take_dirty_overlays();
    let preview = themed_with_accent("#cc33ff");
    driver.apply_live_theme(
        preview.clone(),
        Instant::from_nanos(1000),
        WallTime::from_micros(1000),
    );

    assert_eq!(driver.shell().theme(), &preview);
    let dirty = driver.take_dirty_overlays();
    assert!(dirty.bar_dirty);
    assert!(!paths.theme_config().exists());
    assert!(!paths.palette_config().exists());

    drop(fs::remove_dir_all(&dir));
}
