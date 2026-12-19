#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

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
    fn sync_hyperkey(&self, _spec: Option<HyperKeySpec>) {}
    fn sync_hotkeys(&self, _hotkeys: &BTreeSet<Hotkey>) {}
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
    assert_eq!(
        sink.persisted.lock().expect("lock").as_slice(),
        &[committed]
    );

    drop(bridge);
    drop(_daemon);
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

#[test]
fn daemon_bridge_falls_back_to_standalone_when_daemon_is_absent() {
    let dir = temp_dir("standalone");
    let missing_sock = dir.join("missing-garyd.sock");
    let palette_path = dir.join("palette.toml");
    fs::write(&palette_path, "accent = \"#abcdef\"\n").expect("write palette");

    let mut bridge =
        DaemonBridge::connect_or_standalone(&missing_sock, Some(&palette_path), |_, _| {});
    assert_eq!(bridge.mode(), DaemonBridgeMode::Standalone);
    assert!(!bridge.is_connected());
    let theme = bridge
        .standalone_theme()
        .expect("standalone theme available");
    assert_eq!(
        theme.colors.get("accent").copied(),
        Some(Rgba::parse_hex("#abcdef").expect("hex"))
    );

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
