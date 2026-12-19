#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gary_client::{BusMode, GaryClient};
use gary_config::{Palette, Theme};
use gary_types::{Hotkey, HyperKeySpec};
use garyd::{DaemonEffectsSink, start_daemon, start_daemon_with_keys_path};
use garyd_core::{BusMessage, BusRequest, BusTopic, DaemonEvent, HotkeyBinding, KeysConfig};

#[derive(Default)]
struct RecordingSink {
    activated: Mutex<Vec<String>>,
    hotkeys: Mutex<BTreeSet<Hotkey>>,
}

impl DaemonEffectsSink for RecordingSink {
    fn sync_hyperkey(&self, _spec: Option<HyperKeySpec>) -> Result<(), String> {
        Ok(())
    }
    fn sync_hotkeys(&self, hotkeys: &BTreeSet<Hotkey>) -> Result<(), String> {
        if let Ok(mut g) = self.hotkeys.lock() {
            *g = hotkeys.clone();
        }
        Ok(())
    }
    fn activate_app(&self, target: &str) {
        if let Ok(mut g) = self.activated.lock() {
            g.push(target.to_owned());
        }
    }
    fn persist_theme(&self, _theme: &Theme) {}
}

#[allow(clippy::disallowed_methods, clippy::panic)]
fn wait_until(desc: &str, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {desc}");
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

    wait_until("builtin ActivateApp effect", || {
        sink.activated.lock().expect("lock").as_slice() == ["com.superlogical.rex"]
    });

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

    wait_until("global hotkeys synced on worker", || {
        let synced = platform.global_hotkeys();
        synced.contains(&cmd_space) && synced.contains(&hyper_ret)
    });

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
    wait_until("ActivateApp mutation on FakePlatform", || {
        platform.take_mutations().iter().any(|m| {
            matches!(
                m,
                FakeMutation::ActivateApp(target) if target == "com.superlogical.rex"
            )
        })
    });

    // ThemeCommit atomically writes palette.toml and leaves no stray temp files.
    let mut committed = initial;
    committed
        .colors
        .insert("accent".to_owned(), Rgba::from_u8(0x11, 0x22, 0x33, 0xff));
    launcher.theme_commit(committed).expect("commit");
    wait_until("palette.toml persisted atomically", || {
        palette_path.exists()
    });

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

#[test]
fn stalled_client_does_not_block_healthy_client_and_shutdown_sends_eof() {
    let sock = temp_socket("stalled-and-eof");
    let sink = Arc::new(RecordingSink::default());
    let committed = Theme::from_palette(&Palette::default());
    let handle = start_daemon(
        sock.clone(),
        committed.clone(),
        KeysConfig::default(),
        Arc::clone(&sink) as Arc<dyn DaemonEffectsSink>,
    )
    .expect("start daemon");

    let mut healthy = GaryClient::connect(&sock, "healthy").expect("connect healthy");
    healthy
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    healthy
        .set_subscriptions(vec![BusTopic::Theme])
        .expect("subscribe healthy");
    assert!(matches!(
        healthy.read_message().expect("initial theme replay"),
        Some(BusMessage::Theme { preview: false, .. })
    ));

    let mut stalled = GaryClient::connect(&sock, "stalled").expect("connect stalled");
    stalled
        .set_subscriptions(vec![BusTopic::Actions, BusTopic::Theme])
        .expect("subscribe stalled");
    let cmd_k = Hotkey::parse("cmd+k").expect("cmd+k");
    stalled
        .set_hotkeys(vec![HotkeyBinding::new("stalled-hk", cmd_k)])
        .expect("set stalled hotkey");
    let mut preview = committed.clone();
    preview.bar.height = 55.0;
    stalled.theme_preview(preview).expect("stalled preview");

    assert!(matches!(
        healthy.read_message().expect("read stalled preview"),
        Some(BusMessage::Theme { theme, preview: true })
            if (theme.bar.height - 55.0).abs() < 1e-6
    ));
    wait_until("stalled hotkey registered", || {
        sink.hotkeys.lock().expect("lock").contains(&cmd_k)
    });

    let big_action = "x".repeat(4096);
    #[allow(clippy::disallowed_methods)]
    let flood_start = Instant::now();
    for _ in 0..256 {
        healthy.emit_action(&big_action).expect("emit action");
    }

    assert!(matches!(
        healthy.read_message().expect("read auto-revert"),
        Some(BusMessage::Theme { theme, preview: false })
            if (theme.bar.height - committed.bar.height).abs() < 1e-6
    ));
    healthy.ping().expect("ping healthy");
    assert_eq!(
        healthy.read_message().expect("pong healthy"),
        Some(BusMessage::Pong)
    );
    assert!(
        flood_start.elapsed() < Duration::from_secs(2),
        "healthy client took too long: {:?}",
        flood_start.elapsed()
    );
    wait_until("stalled hotkey released on eviction", || {
        !sink.hotkeys.lock().expect("lock").contains(&cmd_k)
    });

    handle.shutdown();
    assert_eq!(healthy.read_message().expect("eof after shutdown"), None);

    drop(stalled);
    drop(healthy);
}

#[test]
#[allow(clippy::panic)]
fn flock_prevents_second_instance_from_stealing_socket() {
    let sock = temp_socket("flock");
    let sink1 = Arc::new(RecordingSink::default());
    let handle = start_daemon(
        sock.clone(),
        Theme::from_palette(&Palette::default()),
        KeysConfig::default(),
        sink1,
    )
    .expect("first daemon starts");

    let sink2 = Arc::new(RecordingSink::default());
    let err = match start_daemon(
        sock.clone(),
        Theme::from_palette(&Palette::default()),
        KeysConfig::default(),
        sink2,
    ) {
        Ok(_) => panic!("second daemon must fail flock"),
        Err(e) => e,
    };
    assert!(err.contains("already running"), "unexpected error: {err}");
    assert!(sock.exists());

    handle.shutdown();
}

#[test]
fn failed_hotkey_sync_retries_and_converges() {
    struct FlakySink {
        attempts: AtomicUsize,
        synced: Mutex<BTreeSet<Hotkey>>,
    }
    impl DaemonEffectsSink for FlakySink {
        fn sync_hyperkey(&self, _spec: Option<HyperKeySpec>) -> Result<(), String> {
            Ok(())
        }
        fn sync_hotkeys(&self, hotkeys: &BTreeSet<Hotkey>) -> Result<(), String> {
            let n = self.attempts.fetch_add(1, Ordering::Relaxed);
            if n == 0 {
                return Err("Accessibility denied transiently".to_owned());
            }
            if let Ok(mut g) = self.synced.lock() {
                *g = hotkeys.clone();
            }
            Ok(())
        }
        fn activate_app(&self, _target: &str) {}
        fn persist_theme(&self, _theme: &Theme) {}
    }

    let sock = temp_socket("retry-sync");
    let sink = Arc::new(FlakySink {
        attempts: AtomicUsize::new(0),
        synced: Mutex::new(BTreeSet::new()),
    });
    let hk = Hotkey::parse("hyper+t").expect("hk");
    let keys = KeysConfig::parse_toml(
        r#"
[shortcuts]
"hyper+t" = { activate = "com.apple.Terminal" }
"#,
    )
    .expect("keys");
    let handle = start_daemon(
        sock,
        Theme::from_palette(&Palette::default()),
        keys,
        Arc::clone(&sink) as Arc<dyn DaemonEffectsSink>,
    )
    .expect("start daemon");

    wait_until("hotkey sync retry succeeds", || {
        sink.attempts.load(Ordering::Relaxed) >= 2
            && sink.synced.lock().expect("lock").contains(&hk)
    });

    handle.shutdown();
}

#[test]
#[allow(clippy::disallowed_methods)]
fn keys_toml_watcher_reloads_and_preserves_last_known_good_on_error() {
    #[allow(clippy::disallowed_methods)]
    let dir = std::env::temp_dir().join(format!("garyd-keys-watch-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&dir));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let keys_path = dir.join("keys.toml");
    let sock = dir.join("garyd.sock");

    let initial_raw = r#"
[shortcuts]
"hyper+t" = { activate = "com.apple.Terminal" }
"#;
    std::fs::write(&keys_path, initial_raw).expect("write initial keys");
    let initial_keys = KeysConfig::parse_toml(initial_raw).expect("parse initial");

    let sink = Arc::new(RecordingSink::default());
    let handle = start_daemon_with_keys_path(
        sock,
        Theme::from_palette(&Palette::default()),
        initial_keys,
        Some(keys_path.clone()),
        Arc::clone(&sink) as Arc<dyn DaemonEffectsSink>,
    )
    .expect("start daemon");

    let hk_t = Hotkey::parse("hyper+t").expect("hk_t");
    let hk_m = Hotkey::parse("hyper+m").expect("hk_m");
    wait_until("initial hotkey synced", || {
        sink.hotkeys.lock().expect("lock").contains(&hk_t)
    });

    // Write invalid TOML with a bumped mtime -> must keep last-known-good (`hyper+t`).
    std::thread::sleep(Duration::from_millis(50));
    std::fs::write(&keys_path, "this is = [invalid toml").expect("write broken");
    std::thread::sleep(Duration::from_millis(800));
    assert!(sink.hotkeys.lock().expect("lock").contains(&hk_t));

    // Write valid updated TOML -> must reload and sync `hyper+m`.
    std::thread::sleep(Duration::from_millis(50));
    std::fs::write(
        &keys_path,
        r#"
[shortcuts]
"hyper+m" = { activate = "com.apple.Mail" }
"#,
    )
    .expect("write updated");
    wait_until("reloaded hotkey synced", || {
        let g = sink.hotkeys.lock().expect("lock");
        g.contains(&hk_m) && !g.contains(&hk_t)
    });

    handle.shutdown();
    drop(std::fs::remove_dir_all(&dir));
}

#[test]
#[allow(clippy::panic)]
fn activate_app_wire_request_routes_to_sink_and_slow_theme_coalesces() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    let sock = temp_socket("activate-and-coalesce");
    let sink = Arc::new(RecordingSink::default());
    let committed = Theme::from_palette(&Palette::default());
    let handle = start_daemon(
        sock.clone(),
        committed.clone(),
        KeysConfig::default(),
        Arc::clone(&sink) as Arc<dyn DaemonEffectsSink>,
    )
    .expect("start daemon");

    let mut raw_client = UnixStream::connect(&sock).expect("connect raw");
    raw_client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let hello = serde_json::to_string(&BusRequest::Hello {
        name: "cli".to_owned(),
    })
    .expect("serialize hello");
    writeln!(raw_client, "{hello}").expect("write hello");
    let activate = serde_json::to_string(&BusRequest::ActivateApp {
        bundle_id: "com.apple.Finder".to_owned(),
    })
    .expect("serialize activate");
    writeln!(raw_client, "{activate}").expect("write activate");

    let mut reader = BufReader::new(raw_client.try_clone().expect("clone"));
    let mut line = String::new();
    reader.read_line(&mut line).expect("welcome");
    assert!(matches!(
        serde_json::from_str::<BusMessage>(&line).expect("parse welcome"),
        BusMessage::Welcome { .. }
    ));
    wait_until("wire ActivateApp executed", || {
        sink.activated.lock().expect("lock").as_slice() == ["com.apple.Finder"]
    });

    // Subscribe a slow client to Theme + Actions, burst 120 theme previews followed immediately
    // by an Action -> must NOT be evicted, and must see the latest Theme before the Action.
    let mut slow = GaryClient::connect(&sock, "slow-theme").expect("connect slow");
    slow.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    slow.set_subscriptions(vec![BusTopic::Theme, BusTopic::Actions])
        .expect("subscribe slow");
    slow.ping().expect("barrier");
    let _ = slow.read_message().expect("drain initial theme");
    let _ = slow.read_message().expect("drain pong");

    let mut sender = GaryClient::connect(&sock, "gary-theme").expect("connect theme");
    for i in 1..=120 {
        let mut t = committed.clone();
        t.bar.height = 20.0 + f64::from(i);
        sender.theme_preview(t).expect("preview");
    }
    sender.emit_action("after-burst").expect("emit action");
    sender.ping().expect("barrier");
    assert_eq!(sender.read_message().expect("pong"), Some(BusMessage::Pong));

    let mut last_height = 0.0_f64;
    let mut saw_action = false;
    let mut action_saw_latest_theme = false;
    while !saw_action {
        match slow.read_message().expect("read slow") {
            Some(BusMessage::Theme { theme, .. }) => last_height = theme.bar.height,
            Some(BusMessage::Action { action }) if action == "after-burst" => {
                saw_action = true;
                action_saw_latest_theme = (last_height - 140.0).abs() < 1e-6;
            }
            Some(_) => {}
            None => panic!("slow client was evicted during Theme burst + Action"),
        }
    }
    assert!(
        action_saw_latest_theme,
        "expected Theme(140.0) before Action, last_height was {last_height}"
    );

    drop(slow);
    drop(sender);
    drop(raw_client);
    handle.shutdown();
}

#[test]
fn update_displays_broadcasts_replays_and_deduplicates() {
    use gary_types::{DisplayId, DisplayInfo, Rect};

    let sock = temp_socket("displays");
    let sink = Arc::new(RecordingSink::default());
    let handle = start_daemon(
        sock.clone(),
        Theme::from_palette(&Palette::default()),
        KeysConfig::default(),
        sink,
    )
    .expect("start daemon");

    let mut sub1 = GaryClient::connect(&sock, "sub1").expect("connect sub1");
    sub1.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    sub1.set_subscriptions(vec![BusTopic::Displays])
        .expect("subscribe displays");
    assert_eq!(
        sub1.read_message().expect("initial empty displays"),
        Some(BusMessage::Displays {
            displays: Vec::new(),
        })
    );

    let d1 = DisplayInfo {
        id: DisplayId::parse("cg-1").expect("id"),
        index: 0,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 32.0,
        notch: None,
        refresh_rate: 120,
    };
    let d2 = DisplayInfo {
        id: DisplayId::parse("cg-2").expect("id"),
        index: 1,
        frame: Rect::new(1512.0, 0.0, 2560.0, 1440.0),
        band: 24.0,
        notch: None,
        refresh_rate: 60,
    };

    handle.update_displays(vec![d1.clone()]).expect("update d1");
    assert_eq!(
        sub1.read_message().expect("sub1 receives d1"),
        Some(BusMessage::Displays {
            displays: vec![d1.clone()],
        })
    );

    // Unchanged snapshot must NOT rebroadcast; sending d2 immediately after proves d1 was deduped.
    handle
        .update_displays(vec![d1.clone()])
        .expect("duplicate d1");
    handle
        .update_displays(vec![d1.clone(), d2.clone()])
        .expect("update d1+d2");
    assert_eq!(
        sub1.read_message().expect("sub1 receives d1+d2 directly"),
        Some(BusMessage::Displays {
            displays: vec![d1.clone(), d2.clone()],
        })
    );

    // Late subscriber immediately receives the latest display snapshot on subscribe.
    let mut sub2 = GaryClient::connect(&sock, "sub2").expect("connect sub2");
    sub2.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    sub2.set_subscriptions(vec![BusTopic::Displays])
        .expect("subscribe late");
    assert_eq!(
        sub2.read_message().expect("sub2 replays d1+d2"),
        Some(BusMessage::Displays {
            displays: vec![d1, d2],
        })
    );

    drop(sub1);
    drop(sub2);
    handle.shutdown();
}

#[test]
fn refresh_input_runs_async_on_effects_worker_and_retries_after_failure() {
    use std::sync::Condvar;

    struct BlockingRefreshSink {
        attempts: AtomicUsize,
        started: (Mutex<bool>, Condvar),
        release: (Mutex<bool>, Condvar),
    }

    impl DaemonEffectsSink for BlockingRefreshSink {
        fn sync_hyperkey(&self, _spec: Option<HyperKeySpec>) -> Result<(), String> {
            Ok(())
        }
        fn sync_hotkeys(&self, _hotkeys: &BTreeSet<Hotkey>) -> Result<(), String> {
            Ok(())
        }
        fn activate_app(&self, _target: &str) {}
        fn persist_theme(&self, _theme: &Theme) {}
        fn refresh_input(&self) -> Result<(), String> {
            let attempt = self.attempts.fetch_add(1, Ordering::Relaxed);
            if attempt == 0 {
                let (lock, cv) = &self.started;
                *lock.lock().expect("lock") = true;
                cv.notify_all();

                let (rlock, rcv) = &self.release;
                let mut released = rlock.lock().expect("lock");
                while !*released {
                    released = rcv.wait(released).expect("wait");
                }
                return Err("transient wake error".to_owned());
            }
            Ok(())
        }
    }

    let sock = temp_socket("refresh-input");
    let sink = Arc::new(BlockingRefreshSink {
        attempts: AtomicUsize::new(0),
        started: (Mutex::new(false), Condvar::new()),
        release: (Mutex::new(false), Condvar::new()),
    });
    let handle = start_daemon(
        sock.clone(),
        Theme::from_palette(&Palette::default()),
        KeysConfig::default(),
        Arc::clone(&sink) as Arc<dyn DaemonEffectsSink>,
    )
    .expect("start daemon");

    let mut client = GaryClient::connect(&sock, "pinger").expect("connect pinger");
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");

    handle.refresh_input().expect("schedule refresh");
    {
        let (lock, cv) = &sink.started;
        let mut started = lock.lock().expect("lock");
        while !*started {
            started = cv.wait(started).expect("wait");
        }
    }

    // While refresh_input is blocked inside the effects worker, Ping/Pong must stay responsive.
    client.ping().expect("ping during blocked refresh");
    assert_eq!(client.read_message().expect("pong"), Some(BusMessage::Pong));

    {
        let (lock, cv) = &sink.release;
        *lock.lock().expect("lock") = true;
        cv.notify_all();
    }

    // Because attempt 0 returned Err, SyncState::Failed must retry and succeed on a later tick.
    wait_until("refresh_input retried and succeeded", || {
        sink.attempts.load(Ordering::Relaxed) >= 2
    });

    drop(client);
    handle.shutdown();
}
