#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use std::time::Instant;

use gary::daemon_cli::{
    DaemonSubcommand, LAUNCHER_TOGGLE_ACTION, THEME_TOGGLE_ACTION, emit_action,
    parse_daemon_subcommand, parse_emit_action, ping_daemon,
};
use gary::paths::{ParsedCommand, parse_global_args};
use gary_client::GaryClient;
use gary_config::{Palette, Theme};
use gary_types::{Hotkey, HyperKeySpec};
use garyd::{DaemonEffectsSink, start_daemon};
use garyd_core::{BusMessage, BusTopic, KeysConfig};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "gary-daemon-cli-{}-{label}-{seq}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&dir));
    assert!(fs::create_dir_all(&dir).is_ok());
    dir
}

struct NoopSink;

impl DaemonEffectsSink for NoopSink {
    fn sync_hyperkey(&self, _spec: Option<HyperKeySpec>) -> Result<(), String> {
        Ok(())
    }
    fn sync_hotkeys(&self, _hotkeys: &BTreeSet<Hotkey>) -> Result<(), String> {
        Ok(())
    }
    fn activate_app(&self, _target: &str) {}
    fn persist_theme(&self, _theme: &Theme) {}
}

#[test]
fn daemon_cli_arg_parsing_covers_valid_and_invalid_forms() {
    assert_eq!(parse_daemon_subcommand(&[]), Ok(DaemonSubcommand::Start));
    assert_eq!(
        parse_daemon_subcommand(&["start".to_owned()]),
        Ok(DaemonSubcommand::Start)
    );
    assert_eq!(
        parse_daemon_subcommand(&["status".to_owned()]),
        Ok(DaemonSubcommand::Status)
    );
    assert_eq!(
        parse_daemon_subcommand(&["emit".to_owned(), "custom:ping".to_owned()]),
        Ok(DaemonSubcommand::Emit {
            action: "custom:ping".to_owned()
        })
    );
    assert!(parse_daemon_subcommand(&["bogus".to_owned()]).is_err());
    assert!(parse_daemon_subcommand(&["status".to_owned(), "extra".to_owned()]).is_err());
    assert!(parse_daemon_subcommand(&["emit".to_owned()]).is_err());

    assert_eq!(
        parse_emit_action(&["my-plugin:toggle".to_owned()]),
        Ok("my-plugin:toggle")
    );
    assert!(parse_emit_action(&[]).is_err());
    assert!(parse_emit_action(&["   ".to_owned()]).is_err());
    assert!(parse_emit_action(&["a".to_owned(), "b".to_owned()]).is_err());

    let parsed = parse_global_args(vec![
        "--daemon-socket".to_owned(),
        "/tmp/custom-garyd.sock".to_owned(),
        "launcher".to_owned(),
    ])
    .expect("parse global args");
    assert!(matches!(
        parsed,
        ParsedCommand::Run {
            daemon_socket: Some(ref sock),
            command: Some(ref cmd),
            ref args,
            ..
        } if sock == &PathBuf::from("/tmp/custom-garyd.sock")
            && cmd == "launcher"
            && args.is_empty()
    ));
}

#[test]
fn cli_daemon_status_launcher_theme_and_emit_work_against_temp_garyd() {
    let bin = env!("CARGO_BIN_EXE_gary");
    let dir = temp_dir("live-bus");
    let sock = dir.join("garyd.sock");

    // 1. Before garyd starts, status reports running=false and launcher/theme/emit fail cleanly.
    let stopped = Command::new(bin)
        .arg("--daemon-socket")
        .arg(&sock)
        .args(["daemon", "status"])
        .output()
        .expect("daemon status when stopped");
    assert!(!stopped.status.success());
    let stopped_json: serde_json::Value =
        serde_json::from_slice(&stopped.stdout).expect("valid JSON status");
    assert_eq!(stopped_json["running"], false);

    let launcher_err = Command::new(bin)
        .arg("--daemon-socket")
        .arg(&sock)
        .arg("launcher")
        .output()
        .expect("launcher when stopped");
    assert!(!launcher_err.status.success());
    assert!(
        String::from_utf8_lossy(&launcher_err.stderr).contains("garyd is not running"),
        "expected helpful error message, got: {}",
        String::from_utf8_lossy(&launcher_err.stderr)
    );

    // 2. Start in-process garyd in temp dir and subscribe an observer to Actions.
    let daemon = start_daemon(
        sock.clone(),
        Theme::from_palette(&Palette::default()),
        KeysConfig::default(),
        Arc::new(NoopSink),
    )
    .expect("start in-process garyd");

    let mut observer = GaryClient::connect(&sock, "observer").expect("connect observer");
    observer
        .set_subscriptions(vec![BusTopic::Actions])
        .expect("subscribe actions");
    observer
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set timeout");

    // 3. `gary daemon status` pings garyd and returns running=true.
    assert!(ping_daemon(&sock).is_ok());
    let status = Command::new(bin)
        .arg("--daemon-socket")
        .arg(&sock)
        .args(["daemon", "status"])
        .output()
        .expect("daemon status");
    assert!(
        status.status.success(),
        "status failed: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    let status_json: serde_json::Value =
        serde_json::from_slice(&status.stdout).expect("valid JSON");
    assert_eq!(status_json["running"], true);
    assert!(status_json["clientId"].as_u64().is_some());

    // 4. `gary launcher` emits `gary-launcher:toggle`.
    let launcher = Command::new(bin)
        .arg("--daemon-socket")
        .arg(&sock)
        .arg("launcher")
        .output()
        .expect("gary launcher");
    assert!(launcher.status.success());
    assert_eq!(
        observer.read_message().expect("read launcher action"),
        Some(BusMessage::Action {
            action: LAUNCHER_TOGGLE_ACTION.to_owned(),
        })
    );

    // 5. `gary theme` emits `gary-theme:toggle`.
    let theme = Command::new(bin)
        .arg("--daemon-socket")
        .arg(&sock)
        .arg("theme")
        .output()
        .expect("gary theme");
    assert!(theme.status.success());
    assert_eq!(
        observer.read_message().expect("read theme action"),
        Some(BusMessage::Action {
            action: THEME_TOGGLE_ACTION.to_owned(),
        })
    );

    // 6. `gary emit <action>` and `gary daemon emit <action>` emit arbitrary bus actions.
    let emitted = Command::new(bin)
        .arg("--daemon-socket")
        .arg(&sock)
        .args(["emit", "workspace:focus-next"])
        .output()
        .expect("gary emit");
    assert!(emitted.status.success());
    assert_eq!(
        observer.read_message().expect("read emit action"),
        Some(BusMessage::Action {
            action: "workspace:focus-next".to_owned(),
        })
    );

    let daemon_emit = Command::new(bin)
        .arg("--daemon-socket")
        .arg(&sock)
        .args(["daemon", "emit", "custom:reload"])
        .output()
        .expect("gary daemon emit");
    assert!(daemon_emit.status.success());
    assert_eq!(
        observer.read_message().expect("read daemon emit action"),
        Some(BusMessage::Action {
            action: "custom:reload".to_owned(),
        })
    );

    // Direct helper check as well.
    emit_action(&sock, "direct:ping").expect("direct emit");
    assert_eq!(
        observer.read_message().expect("read direct action"),
        Some(BusMessage::Action {
            action: "direct:ping".to_owned(),
        })
    );

    // 7. Missing action returns usage error (EX_USAGE = 64).
    let missing_action = Command::new(bin)
        .arg("--daemon-socket")
        .arg(&sock)
        .arg("emit")
        .output()
        .expect("gary emit missing arg");
    assert_eq!(
        missing_action.status.code(),
        Some(gary_protocol::ProcessExit::Usage.code())
    );

    drop(observer);
    drop(daemon);
    drop(fs::remove_dir_all(&dir));
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            drop(self.0.kill());
            drop(self.0.wait());
        }
    }
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "integration test polls spawned garyd subprocess startup and SIGTERM exit"
)]
fn cli_daemon_start_forwards_socket_and_shuts_down_cleanly_on_sigterm() {
    let gary_bin = Path::new(env!("CARGO_BIN_EXE_gary"));
    let garyd_bin = gary_bin
        .parent()
        .expect("gary binary parent dir")
        .join("garyd");
    assert!(
        garyd_bin.is_file(),
        "expected garyd binary beside gary at {}",
        garyd_bin.display()
    );

    let dir = temp_dir("daemon-start");
    let sock = dir.join("garyd.sock");

    let child = Command::new(gary_bin)
        .arg("--config-dir")
        .arg(&dir)
        .arg("--daemon-socket")
        .arg(&sock)
        .args(["daemon", "start"])
        .spawn()
        .expect("spawn gary daemon start");
    let mut guard = ChildGuard(child);

    let deadline = Instant::now() + Duration::from_secs(5);
    let status_out = loop {
        let out = Command::new(gary_bin)
            .arg("--daemon-socket")
            .arg(&sock)
            .args(["daemon", "status"])
            .output()
            .expect("poll daemon status");
        if out.status.success() {
            break out;
        }
        assert!(
            Instant::now() < deadline,
            "garyd did not become ready at {}: {}",
            sock.display(),
            String::from_utf8_lossy(&out.stdout)
        );
        std::thread::sleep(Duration::from_millis(25));
    };

    let status_json: serde_json::Value =
        serde_json::from_slice(&status_out.stdout).expect("valid JSON status");
    assert_eq!(status_json["running"], true);
    assert!(sock.exists(), "socket should exist while garyd is running");

    let kill_status = Command::new("/bin/kill")
        .args(["-TERM", &guard.0.id().to_string()])
        .status()
        .expect("send SIGTERM to garyd");
    assert!(kill_status.success(), "kill -TERM failed");

    let stop_deadline = Instant::now() + Duration::from_secs(5);
    let exit_status = loop {
        if let Some(status) = guard.0.try_wait().expect("poll garyd exit") {
            break status;
        }
        assert!(
            Instant::now() < stop_deadline,
            "garyd did not exit cleanly after SIGTERM"
        );
        std::thread::sleep(Duration::from_millis(25));
    };

    assert!(
        exit_status.success(),
        "expected clean exit status 0 after SIGTERM, got: {exit_status}"
    );
    assert!(
        !sock.exists(),
        "garyd should remove {} on clean shutdown",
        sock.display()
    );

    let after = Command::new(gary_bin)
        .arg("--daemon-socket")
        .arg(&sock)
        .args(["daemon", "status"])
        .output()
        .expect("daemon status after shutdown");
    assert!(!after.status.success());
    let after_json: serde_json::Value =
        serde_json::from_slice(&after.stdout).expect("valid JSON status");
    assert_eq!(after_json["running"], false);

    drop(guard);
    drop(fs::remove_dir_all(&dir));
}
