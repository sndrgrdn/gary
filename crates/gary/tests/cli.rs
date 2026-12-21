#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use gary::paths::{
    ParsedCommand, PathOverrides, parse_global_args, resolve_paths, supervisor_child_args,
};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn temp_dir(tag: &str) -> PathBuf {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("gary-cli-{tag}-{}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&tmp).is_ok());
    tmp
}

#[test]
fn cli_help_doctor_permissions_and_restore_after_are_hermetic() {
    let bin = env!("CARGO_BIN_EXE_gary");
    let tmp = temp_dir("test");
    let sock = tmp.join("gary.sock");

    let help = Command::new(bin).arg("--help").output().expect("help");
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("(Rune)"));
    assert!(help_text.contains("plugin <list|enable|disable>"));
    assert!(!help_text.contains("rescan"));
    assert!(!help_text.contains("launcher"));
    assert!(!help_text.contains("theme                         Toggle"));

    let doc = Command::new(bin)
        .arg("--config-dir")
        .arg(&tmp)
        .arg("--socket")
        .arg(&sock)
        .arg("doctor")
        .output()
        .expect("doctor");
    assert!(
        doc.status.success(),
        "doctor failed: {}",
        String::from_utf8_lossy(&doc.stdout)
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&doc.stdout).expect("doctor emits valid JSON");
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["capabilities"], 33);
    assert_eq!(parsed["platform"]["featuresAvailable"], 17);
    assert_eq!(parsed["platform"]["featuresTotal"], 17);
    assert_eq!(parsed["platform"]["symbolsAvailable"], true);
    assert_eq!(parsed["platform"]["symbolsAvailable"], true);

    let restore = Command::new(bin)
        .arg("--config-dir")
        .arg(&tmp)
        .arg("restore-after")
        .output()
        .expect("restore-after");
    assert!(restore.status.success());
    assert!(String::from_utf8_lossy(&restore.stdout).contains("nothing to restore"));

    let perms = Command::new(bin)
        .arg("permissions")
        .arg("check")
        .output()
        .expect("permissions check");
    assert!(perms.status.success());
    let perms_json: serde_json::Value =
        serde_json::from_slice(&perms.stdout).expect("permissions JSON");
    assert_eq!(
        perms_json["statuses"].as_object().map(serde_json::Map::len),
        Some(9)
    );

    drop(fs::remove_dir_all(tmp));
}

#[test]
fn cli_plugin_list_enable_disable_are_hermetic() {
    let bin = env!("CARGO_BIN_EXE_gary");
    let tmp = temp_dir("plugin-cli");

    let initial = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "list"])
        .output()
        .expect("plugin list initial");
    assert!(initial.status.success());
    let initial_json: serde_json::Value =
        serde_json::from_slice(&initial.stdout).expect("list JSON");
    assert_eq!(
        initial_json["builtins"],
        serde_json::json!(["gary.menu", "gary.wm"])
    );
    assert_eq!(initial_json["enabled"], serde_json::json!([]));

    let enabled = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "enable", "user.sample"])
        .output()
        .expect("plugin enable");
    assert!(enabled.status.success());

    let listed = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "list"])
        .output()
        .expect("plugin list");
    assert!(listed.status.success());
    let list_json: serde_json::Value = serde_json::from_slice(&listed.stdout).expect("list JSON");
    assert_eq!(
        list_json["builtins"],
        serde_json::json!(["gary.menu", "gary.wm"])
    );
    assert_eq!(list_json["enabled"], serde_json::json!(["user.sample"]));

    let disabled = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "disable", "user.sample"])
        .output()
        .expect("plugin disable");
    assert!(disabled.status.success());

    let after = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "list"])
        .output()
        .expect("plugin list after disable");
    assert!(after.status.success());
    let after_json: serde_json::Value = serde_json::from_slice(&after.stdout).expect("list JSON");
    assert_eq!(after_json["enabled"], serde_json::json!([]));

    let invalid_id = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "enable", "BAD ID"])
        .output()
        .expect("plugin enable invalid");
    assert_eq!(
        invalid_id.status.code(),
        Some(gary_protocol::ProcessExit::Usage.code())
    );

    for removed_sub in ["new", "install", "remove", "sync", "check", "api"] {
        let out = Command::new(bin)
            .args(["--config-dir"])
            .arg(&tmp)
            .args(["plugin", removed_sub])
            .output()
            .expect("removed plugin subcommand");
        assert_eq!(
            out.status.code(),
            Some(gary_protocol::ProcessExit::Usage.code()),
            "plugin {removed_sub} should return usage exit"
        );
    }

    drop(fs::remove_dir_all(tmp));
}

#[test]
fn supervisor_child_paths_match_default_root_and_config_dir_bit_for_bit() {
    let defaults = resolve_paths(&PathOverrides::default());
    let root_dir = PathBuf::from("/tmp/gary-path-root");
    let config_dir = PathBuf::from("/tmp/gary-path-config");
    let support_dir = PathBuf::from("/tmp/gary-path-support");
    let log_path = PathBuf::from("/tmp/gary-path.log");
    let socket_path = PathBuf::from("/tmp/gary-path.sock");

    let cases: Vec<(&str, Vec<String>, gary_config::GaryPaths)> = vec![
        ("default", vec!["supervise".to_owned()], defaults.clone()),
        (
            "--root",
            vec![
                "--root".to_owned(),
                root_dir.display().to_string(),
                "supervise".to_owned(),
            ],
            gary_config::GaryPaths::under_root(&root_dir),
        ),
        (
            "--config-dir",
            vec![
                "--config-dir".to_owned(),
                config_dir.display().to_string(),
                "supervise".to_owned(),
            ],
            gary_config::GaryPaths::new(
                config_dir.clone(),
                config_dir.join("support"),
                defaults.socket_path.clone(),
                config_dir.join("gary.log"),
            ),
        ),
        (
            "explicit paths",
            vec![
                "--support-dir".to_owned(),
                support_dir.display().to_string(),
                "--config-dir".to_owned(),
                config_dir.display().to_string(),
                "--log".to_owned(),
                log_path.display().to_string(),
                "--socket".to_owned(),
                socket_path.display().to_string(),
                "supervise".to_owned(),
            ],
            gary_config::GaryPaths::new(config_dir, support_dir, socket_path, log_path),
        ),
    ];

    for (label, argv, expected) in cases {
        let Ok(ParsedCommand::Run {
            paths: parent_paths,
            command: Some(command),
            ..
        }) = parse_global_args(argv)
        else {
            panic!("{label}: expected supervise command");
        };
        assert_eq!(command, "supervise", "{label}");
        assert_eq!(parent_paths, expected, "{label} parent paths");

        let child_argv: Vec<String> = supervisor_child_args(&parent_paths)
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let Ok(ParsedCommand::Run {
            paths: child_paths,
            command: Some(child_command),
            args: child_args,
            ..
        }) = parse_global_args(child_argv)
        else {
            panic!("{label}: expected supervised app command");
        };
        assert_eq!(child_command, "app", "{label}");
        assert!(child_args.is_empty(), "{label}");
        assert_eq!(child_paths, expected, "{label} child paths");
    }
}

#[test]
fn invalid_shell_json_and_failed_restore_exit_with_error() {
    let bin = env!("CARGO_BIN_EXE_gary");
    let tmp = temp_dir("strict-errors");

    fs::write(tmp.join("shell.json"), "{ not valid json").expect("write invalid shell");
    let bad_list = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "list"])
        .output()
        .expect("list invalid shell.json");
    assert!(!bad_list.status.success());
    assert_eq!(bad_list.status.code(), Some(1));

    let bad_enable = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "enable", "user.sample"])
        .output()
        .expect("enable invalid shell.json");
    assert!(!bad_enable.status.success());
    assert_eq!(bad_enable.status.code(), Some(1));

    let config_dir = tmp.join("restore-config");
    let support_dir = tmp.join("restore-support");
    fs::create_dir_all(&support_dir).expect("create restore support dir");
    let marker = support_dir.join("system-restore.json");
    fs::write(&marker, "{ malformed restore state").expect("write malformed restore marker");
    let failed_restore = Command::new(bin)
        .args(["--config-dir"])
        .arg(&config_dir)
        .args(["--support-dir"])
        .arg(&support_dir)
        .args(["restore-after"])
        .output()
        .expect("restore-after failure");
    assert!(!failed_restore.status.success());
    assert_eq!(failed_restore.status.code(), Some(1));
    assert!(
        marker.exists(),
        "failed restore must keep the restore marker"
    );

    drop(fs::remove_dir_all(tmp));
}
