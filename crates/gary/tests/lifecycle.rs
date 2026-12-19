#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use gary::login::{
    LAUNCH_AGENT_FILENAME, LAUNCH_AGENT_LABEL, LoginOnPlan, LoginSubcommand, escape_xml,
    is_launch_agent_installed, launch_agent_path, parse_login_subcommand, plan_login_on,
    remove_launch_agent_plist, render_launch_agent_plist, write_launch_agent_plist,
};
use gary::paths::{ParsedCommand, parse_global_args, supervisor_child_args_with_daemon};
use gary::supervise::{
    CompanionAction, CompanionState, CompanionSupervisor, ReadinessResult, StackBinaries,
    companion_child_args, garyd_child_args, resolve_binary, resolve_stack_binaries,
    run_supervisor_with_binaries, wait_for_garyd_ready,
};
use gary_config::{GaryPaths, Palette, Theme};
use gary_protocol::{ProcessExit, Response};
use gary_types::{Hotkey, HyperKeySpec, Instant};
use garyd::{DaemonEffectsSink, start_daemon};
use garyd_core::KeysConfig;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "gary-lifecycle-{}-{label}-{seq}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&dir));
    assert!(fs::create_dir_all(&dir).is_ok(), "create temp dir");
    dir
}

fn write_fake_bin(dir: &Path, name: &str, executable: bool) -> PathBuf {
    assert!(fs::create_dir_all(dir).is_ok(), "create bin dir");
    let path = dir.join(name);
    assert!(
        fs::write(&path, "#!/bin/sh\nexit 0\n").is_ok(),
        "write fake bin"
    );
    let mode = if executable { 0o755 } else { 0o644 };
    assert!(
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).is_ok(),
        "chmod fake bin"
    );
    path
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
fn login_subcommand_parsing_accepts_valid_and_rejects_invalid() {
    assert_eq!(parse_login_subcommand(&[]), Ok(LoginSubcommand::Status));
    assert_eq!(
        parse_login_subcommand(&["status".to_owned()]),
        Ok(LoginSubcommand::Status)
    );
    assert_eq!(
        parse_login_subcommand(&["on".to_owned()]),
        Ok(LoginSubcommand::On)
    );
    assert_eq!(
        parse_login_subcommand(&["off".to_owned()]),
        Ok(LoginSubcommand::Off)
    );
    assert!(parse_login_subcommand(&["restart".to_owned()]).is_err());
    assert!(parse_login_subcommand(&["on".to_owned(), "extra".to_owned()]).is_err());
    assert!(parse_login_subcommand(&["status".to_owned(), "extra".to_owned()]).is_err());
}

#[test]
fn launch_agent_plist_contains_required_keys_escapes_xml_and_passes_plutil() {
    let dir = temp_dir("plist");
    let home = dir.join("user");
    let plist_path = launch_agent_path(&home);
    assert_eq!(
        plist_path,
        home.join("Library")
            .join("LaunchAgents")
            .join(LAUNCH_AGENT_FILENAME)
    );

    assert_eq!(
        escape_xml("a&b<c>d\"e'f"),
        "a&amp;b&lt;c&gt;d&quot;e&apos;f"
    );

    let bin = Path::new("/Applications/Gary & Friends/Gary's <App>.app/Contents/MacOS/gary");
    let log = Path::new("/Users/test/Library/Logs/gary \"main\".log");
    let xml = render_launch_agent_plist(bin, log);

    assert!(xml.contains(&format!("<string>{LAUNCH_AGENT_LABEL}</string>")));
    assert!(xml.contains("<string>/Applications/Gary &amp; Friends/Gary&apos;s &lt;App&gt;.app/Contents/MacOS/gary</string>"));
    assert!(xml.contains("<string>supervise</string>"));
    assert!(xml.contains("<key>ProcessType</key>\n\t<string>Interactive</string>"));
    assert!(xml.contains("<key>LimitLoadToSessionType</key>\n\t<string>Aqua</string>"));
    assert!(xml.contains("<key>RunAtLoad</key>\n\t<true/>"));
    assert!(xml.contains("<key>KeepAlive</key>\n\t<true/>"));
    assert!(xml.contains("<key>StandardOutPath</key>\n\t<string>/Users/test/Library/Logs/gary &quot;main&quot;.log</string>"));
    assert!(xml.contains("<key>StandardErrorPath</key>\n\t<string>/Users/test/Library/Logs/gary &quot;main&quot;.log</string>"));

    assert!(!is_launch_agent_installed(&plist_path));
    write_launch_agent_plist(&plist_path, &xml).expect("write plist atomically");
    assert!(is_launch_agent_installed(&plist_path));
    assert_eq!(fs::read_to_string(&plist_path).expect("read plist"), xml);

    let lint = Command::new("/usr/bin/plutil")
        .args(["-lint", "-s"])
        .arg(&plist_path)
        .status()
        .expect("run plutil -lint");
    assert!(lint.success(), "generated plist failed plutil -lint");

    assert!(remove_launch_agent_plist(&plist_path).expect("remove existing plist"));
    assert!(!is_launch_agent_installed(&plist_path));
    assert!(!remove_launch_agent_plist(&plist_path).expect("remove absent plist is ok"));

    drop(fs::remove_dir_all(dir));
}

#[test]
fn cli_help_documents_login_and_invalid_login_returns_usage_exit() {
    let bin = env!("CARGO_BIN_EXE_gary");
    let help = Command::new(bin)
        .arg("--help")
        .output()
        .expect("gary --help");
    assert!(help.status.success());
    let stdout = String::from_utf8_lossy(&help.stdout);
    assert!(stdout.contains("login [on|off|status]"));

    let bad = Command::new(bin)
        .args(["login", "invalid"])
        .output()
        .expect("gary login invalid");
    assert_eq!(
        bad.status.code(),
        Some(gary_protocol::ProcessExit::Usage.code())
    );
    assert!(String::from_utf8_lossy(&bad.stderr).contains("unknown login subcommand"));
}

#[test]
fn resolve_binary_prefers_executable_sibling_then_path_fallback() {
    let dir = temp_dir("resolve-bin");
    let exe_dir = dir.join("bundle").join("MacOS");
    let path_a = dir.join("path-a");
    let path_b = dir.join("path-b");
    let exe = write_fake_bin(&exe_dir, "gary", true);

    let sibling_garyd = write_fake_bin(&exe_dir, "garyd", true);
    let _path_garyd = write_fake_bin(&path_a, "garyd", true);
    let _nonexec_launcher = write_fake_bin(&exe_dir, "gary-launcher", false);
    let path_launcher = write_fake_bin(&path_b, "gary-launcher", true);
    let _nonexec_theme = write_fake_bin(&path_a, "gary-theme", false);

    let path_var = std::env::join_paths([&path_a, &path_b]).expect("join PATH");
    assert_eq!(
        resolve_binary("garyd", &exe, Some(path_var.as_os_str())),
        Some(sibling_garyd.clone())
    );
    assert_eq!(
        resolve_binary("gary-launcher", &exe, Some(path_var.as_os_str())),
        Some(path_launcher.clone())
    );
    assert_eq!(
        resolve_binary("gary-theme", &exe, Some(path_var.as_os_str())),
        None
    );

    let stack = resolve_stack_binaries(&exe, Some(path_var.as_os_str()));
    assert_eq!(stack.gary, exe);
    assert_eq!(stack.garyd, Some(sibling_garyd));
    assert_eq!(stack.launcher, Some(path_launcher));
    assert_eq!(stack.theme, None);

    drop(fs::remove_dir_all(dir));
}

#[test]
fn child_arg_builders_forward_paths_and_daemon_socket() {
    let paths = GaryPaths::under_root(Path::new("/tmp/gary-root"));
    let daemon_sock = Path::new("/tmp/custom-garyd.sock");

    let app_argv: Vec<String> = supervisor_child_args_with_daemon(&paths, daemon_sock)
        .into_iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    let parsed = parse_global_args(app_argv).expect("parse forwarded app args");
    assert!(matches!(
        parsed,
        ParsedCommand::Run {
            paths: ref p,
            daemon_socket: Some(ref ds),
            command: Some(ref cmd),
            ref args,
        } if p == &paths && ds == daemon_sock && cmd == "app" && args.is_empty()
    ));

    assert_eq!(
        garyd_child_args(&paths, daemon_sock),
        vec![
            OsString::from("--socket"),
            OsString::from("/tmp/custom-garyd.sock"),
            OsString::from("--config-dir"),
            paths.config_dir.as_os_str().to_os_string(),
        ]
    );
    assert_eq!(
        companion_child_args(daemon_sock),
        vec![
            OsString::from("--socket"),
            OsString::from("/tmp/custom-garyd.sock"),
        ]
    );
}

#[test]
fn companion_supervisor_backs_off_and_respects_restart_budget() {
    assert_eq!(
        CompanionSupervisor::backoff_delay(1),
        Duration::from_secs(1)
    );
    assert_eq!(
        CompanionSupervisor::backoff_delay(2),
        Duration::from_secs(2)
    );
    assert_eq!(
        CompanionSupervisor::backoff_delay(3),
        Duration::from_secs(4)
    );
    assert_eq!(
        CompanionSupervisor::backoff_delay(4),
        Duration::from_secs(8)
    );
    assert_eq!(
        CompanionSupervisor::backoff_delay(10),
        Duration::from_secs(30)
    );

    let mut sup = CompanionSupervisor::new();
    let mut now = Instant::from_nanos(0);
    assert_eq!(sup.state(), CompanionState::Stopped);
    assert_eq!(sup.start(), CompanionAction::Spawn);
    assert_eq!(sup.state(), CompanionState::Running);
    sup.check_invariants().expect("invariants");

    for expected_delay_secs in [1u64, 2, 4, 8] {
        let retry_at = now.saturating_add(Duration::from_secs(expected_delay_secs));
        assert_eq!(sup.on_exit(now), CompanionAction::WaitUntil(retry_at));
        assert_eq!(sup.state(), CompanionState::BackingOff { retry_at });
        assert_eq!(sup.poll(now), CompanionAction::WaitUntil(retry_at));
        now = retry_at;
        assert_eq!(sup.poll(now), CompanionAction::Spawn);
        assert_eq!(sup.state(), CompanionState::Running);
        sup.check_invariants().expect("invariants");
    }

    assert_eq!(sup.on_exit(now), CompanionAction::NoOp);
    assert_eq!(sup.state(), CompanionState::GaveUp);
    assert_eq!(sup.start(), CompanionAction::NoOp);
    assert_eq!(
        sup.poll(now.saturating_add(Duration::from_secs(120))),
        CompanionAction::NoOp
    );
    sup.check_invariants().expect("invariants");
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "integration test sleeps briefly before starting in-process garyd"
)]
fn wait_for_garyd_ready_handles_running_delayed_timeout_and_abort() {
    let dir = temp_dir("ready");
    let missing_sock = dir.join("missing.sock");

    let timed_out = wait_for_garyd_ready(
        &missing_sock,
        Duration::from_millis(80),
        Duration::from_millis(20),
        || None,
    );
    assert!(matches!(timed_out, ReadinessResult::TimedOut { .. }));

    let aborted = wait_for_garyd_ready(
        &missing_sock,
        Duration::from_secs(2),
        Duration::from_millis(20),
        || Some("shutdown".to_owned()),
    );
    assert_eq!(aborted, ReadinessResult::Aborted("shutdown".to_owned()));

    let live_sock = dir.join("live.sock");
    let daemon = start_daemon(
        live_sock.clone(),
        Theme::from_palette(&Palette::default()),
        KeysConfig::default(),
        Arc::new(NoopSink),
    )
    .expect("start in-process garyd");
    let immediate = wait_for_garyd_ready(
        &live_sock,
        Duration::from_secs(1),
        Duration::from_millis(20),
        || None,
    );
    assert!(matches!(immediate, ReadinessResult::Ready(_)));
    drop(daemon);

    let delayed_sock = dir.join("delayed.sock");
    let delayed_sock_thread = delayed_sock.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        let d = start_daemon(
            delayed_sock_thread,
            Theme::from_palette(&Palette::default()),
            KeysConfig::default(),
            Arc::new(NoopSink),
        )
        .expect("start delayed garyd");
        tx.send(()).expect("signal ready");
        d
    });

    let delayed = wait_for_garyd_ready(
        &delayed_sock,
        Duration::from_secs(2),
        Duration::from_millis(15),
        || None,
    );
    assert!(matches!(delayed, ReadinessResult::Ready(_)));
    rx.recv_timeout(Duration::from_secs(1))
        .expect("thread signaled");
    let d = handle.join().expect("join thread");
    drop(d);
    drop(fs::remove_dir_all(dir));
}

fn write_marker_script(dir: &Path, name: &str, marker: &Path) -> PathBuf {
    assert!(fs::create_dir_all(dir).is_ok(), "create script dir");
    let path = dir.join(name);
    let script = format!(
        "#!/bin/sh\necho started > \"{}\"\ntrap 'exit 0' TERM INT\nwhile :; do sleep 0.05; done\n",
        marker.display()
    );
    assert!(fs::write(&path, script).is_ok(), "write marker script");
    assert!(
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).is_ok(),
        "chmod marker script"
    );
    path
}

#[test]
fn plan_login_on_covers_all_plist_and_loaded_combinations() {
    assert_eq!(plan_login_on(Some("same"), "same", true), LoginOnPlan::NoOp);
    assert_eq!(
        plan_login_on(Some("same"), "same", false),
        LoginOnPlan::BootstrapExisting
    );
    assert_eq!(
        plan_login_on(None, "new", false),
        LoginOnPlan::WriteAndBootstrap
    );
    assert_eq!(
        plan_login_on(Some("old"), "new", false),
        LoginOnPlan::WriteAndBootstrap
    );
    assert_eq!(
        plan_login_on(Some("old"), "new", true),
        LoginOnPlan::WriteReloadAndBootstrap
    );
    assert_eq!(
        plan_login_on(None, "new", true),
        LoginOnPlan::WriteReloadAndBootstrap
    );
}

#[test]
fn run_supervisor_returns_already_running_without_spawning_or_restoring() {
    let dir = temp_dir("dup-supervise");
    let paths = GaryPaths::under_root(&dir);
    let daemon_sock = dir.join("garyd.sock");
    let listener = UnixListener::bind(&paths.socket_path).expect("bind fake gary socket");
    let pong = Response::Ok {
        value: serde_json::json!("pong"),
    }
    .encode_line()
    .expect("encode pong");
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept ping");
        let mut line = String::new();
        let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
        reader.read_line(&mut line).expect("read ping");
        stream.write_all(pong.as_bytes()).expect("write pong");
        stream.flush().expect("flush pong");
    });

    let bin_dir = dir.join("bin");
    let app_marker = dir.join("app.started");
    let daemon_marker = dir.join("garyd.started");
    let launcher_marker = dir.join("launcher.started");
    let theme_marker = dir.join("theme.started");
    let binaries = StackBinaries {
        gary: write_marker_script(&bin_dir, "gary", &app_marker),
        garyd: Some(write_marker_script(&bin_dir, "garyd", &daemon_marker)),
        launcher: Some(write_marker_script(
            &bin_dir,
            "gary-launcher",
            &launcher_marker,
        )),
        theme: Some(write_marker_script(&bin_dir, "gary-theme", &theme_marker)),
    };

    let restored = AtomicBool::new(false);
    let shutdown = Arc::new(AtomicBool::new(false));
    let exit = run_supervisor_with_binaries(&paths, &daemon_sock, binaries, shutdown, || {
        restored.store(true, Ordering::SeqCst);
    });
    server.join().expect("join fake gary server");

    assert_eq!(exit, ProcessExit::AlreadyRunning);
    assert!(!restored.load(Ordering::SeqCst));
    assert!(!app_marker.exists());
    assert!(!daemon_marker.exists());
    assert!(!launcher_marker.exists());
    assert!(!theme_marker.exists());
    drop(fs::remove_dir_all(dir));
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "integration test polls marker files and triggers clean supervisor shutdown"
)]
fn run_supervisor_gates_overlays_on_garyd_readiness_and_restores_on_shutdown() {
    let dir = temp_dir("gate-overlays");
    let paths = GaryPaths::under_root(&dir);
    let missing_daemon_sock = dir.join("missing-garyd.sock");
    let bin_dir = dir.join("bin");
    let app_marker = dir.join("app.started");
    let launcher_marker = dir.join("launcher.started");
    let theme_marker = dir.join("theme.started");

    let binaries = StackBinaries {
        gary: write_marker_script(&bin_dir, "gary", &app_marker),
        garyd: None,
        launcher: Some(write_marker_script(
            &bin_dir,
            "gary-launcher",
            &launcher_marker,
        )),
        theme: Some(write_marker_script(&bin_dir, "gary-theme", &theme_marker)),
    };

    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_trigger = Arc::clone(&shutdown);
    let app_marker_wait = app_marker.clone();
    let trigger = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !app_marker_wait.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(120));
        shutdown_trigger.store(true, Ordering::SeqCst);
    });

    let restored = AtomicBool::new(false);
    let exit =
        run_supervisor_with_binaries(&paths, &missing_daemon_sock, binaries, shutdown, || {
            restored.store(true, Ordering::SeqCst);
        });
    trigger.join().expect("join shutdown trigger");

    assert_eq!(exit, ProcessExit::Ok);
    assert!(app_marker.exists(), "gary app should have started");
    assert!(
        !launcher_marker.exists(),
        "launcher must not spawn while garyd is not ready"
    );
    assert!(
        !theme_marker.exists(),
        "theme must not spawn while garyd is not ready"
    );
    assert!(
        restored.load(Ordering::SeqCst),
        "restore_after must run on clean shutdown after app started"
    );

    let live_daemon_sock = dir.join("live-garyd.sock");
    let daemon = start_daemon(
        live_daemon_sock.clone(),
        Theme::from_palette(&Palette::default()),
        KeysConfig::default(),
        Arc::new(NoopSink),
    )
    .expect("start in-process garyd");

    let app_marker2 = dir.join("app2.started");
    let launcher_marker2 = dir.join("launcher2.started");
    let theme_marker2 = dir.join("theme2.started");
    let binaries2 = StackBinaries {
        gary: write_marker_script(&bin_dir, "gary2", &app_marker2),
        garyd: None,
        launcher: Some(write_marker_script(
            &bin_dir,
            "gary-launcher2",
            &launcher_marker2,
        )),
        theme: Some(write_marker_script(&bin_dir, "gary-theme2", &theme_marker2)),
    };

    let shutdown2 = Arc::new(AtomicBool::new(false));
    let shutdown2_trigger = Arc::clone(&shutdown2);
    let l2 = launcher_marker2.clone();
    let t2 = theme_marker2.clone();
    let a2 = app_marker2.clone();
    let trigger2 = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while (!a2.exists() || !l2.exists() || !t2.exists()) && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        shutdown2_trigger.store(true, Ordering::SeqCst);
    });

    let restored2 = AtomicBool::new(false);
    let exit2 =
        run_supervisor_with_binaries(&paths, &live_daemon_sock, binaries2, shutdown2, || {
            restored2.store(true, Ordering::SeqCst);
        });
    trigger2.join().expect("join shutdown2 trigger");
    drop(daemon);

    assert_eq!(exit2, ProcessExit::Ok);
    assert!(app_marker2.exists(), "gary app should have started");
    assert!(
        launcher_marker2.exists(),
        "launcher should spawn when garyd is ready"
    );
    assert!(
        theme_marker2.exists(),
        "theme should spawn when garyd is ready"
    );
    assert!(restored2.load(Ordering::SeqCst));

    drop(fs::remove_dir_all(dir));
}
