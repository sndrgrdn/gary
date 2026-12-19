#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use gary::paths::{
    ParsedCommand, PathOverrides, parse_global_args, resolve_paths, supervisor_child_args,
};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[test]
fn cli_help_doctor_permissions_and_restore_after_are_hermetic() {
    let bin = env!("CARGO_BIN_EXE_gary");
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("gary-cli-test-{}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&tmp).is_ok());
    let sock = tmp.join("gary.sock");

    let help = Command::new(bin).arg("--help").output().expect("help");
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("Rune + PsychoScript"));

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
    assert_eq!(parsed["capabilities"], 32);
    assert_eq!(parsed["platform"]["featuresAvailable"], 17);
    assert_eq!(parsed["platform"]["featuresTotal"], 17);
    assert_eq!(parsed["platform"]["visionAvailable"], true);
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
fn cli_plugin_new_enable_disable_install_sync_remove_are_hermetic() {
    let bin = env!("CARGO_BIN_EXE_gary");
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("gary-plugin-cli-{}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&tmp).is_ok());

    // 1. Scaffold a new user plugin
    let created = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "new", "user.sample"])
        .output()
        .expect("plugin new");
    assert!(
        created.status.success(),
        "plugin new failed: {}",
        String::from_utf8_lossy(&created.stderr)
    );

    // 2. Enable & list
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
    assert_eq!(list_json["user"], serde_json::json!(["user.sample"]));
    assert_eq!(list_json["enabled"], serde_json::json!(["user.sample"]));

    // 3. Install a local package directory into the managed package store, sync, and remove
    let pkg_src = tmp.join("ext-pkg");
    let pkg_plugin = pkg_src.join("ext.widget");
    assert!(fs::create_dir_all(&pkg_plugin).is_ok());
    fs::write(
        pkg_plugin.join("manifest.json"),
        r#"{
  "schemaVersion": 2,
  "id": "ext.widget",
  "name": "Ext Widget",
  "kinds": ["bar-widget"],
  "entryPoints": { "bar-widget": "index.tsx" }
}"#,
    )
    .expect("write pkg manifest");
    fs::write(
        pkg_plugin.join("index.tsx"),
        "export function render() { return <text>ok</text>; }\n",
    )
    .expect("write pkg entry");

    let inst = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "install"])
        .arg(&pkg_src)
        .output()
        .expect("plugin install");
    assert!(
        inst.status.success(),
        "plugin install failed: {}",
        String::from_utf8_lossy(&inst.stderr)
    );
    let inst_json: serde_json::Value = serde_json::from_slice(&inst.stdout).expect("inst JSON");
    let installed_id = inst_json["installed"]
        .as_str()
        .expect("installed id")
        .to_owned();

    let synced = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "sync"])
        .output()
        .expect("plugin sync");
    assert!(synced.status.success());
    let sync_json: serde_json::Value = serde_json::from_slice(&synced.stdout).expect("sync JSON");
    assert_eq!(sync_json["upToDate"], true);

    let removed = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "remove", &installed_id])
        .output()
        .expect("plugin remove");
    assert!(removed.status.success());

    let disabled = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "disable", "user.sample"])
        .output()
        .expect("plugin disable");
    assert!(disabled.status.success());

    // 4. `gary plugin api` prints zero-drift signatures from the binary itself
    let api_overview = Command::new(bin)
        .args(["plugin", "api"])
        .output()
        .expect("plugin api");
    assert!(api_overview.status.success());
    let api_text = String::from_utf8_lossy(&api_overview.stdout);
    assert!(api_text.contains("@gary/storage"));
    assert!(api_text.contains("@gary/exec"));

    let api_exec = Command::new(bin)
        .args(["plugin", "api", "exec"])
        .output()
        .expect("plugin api exec");
    assert!(api_exec.status.success());
    let api_exec_text = String::from_utf8_lossy(&api_exec.stdout);
    assert!(api_exec_text.contains("export function spawn("));

    // 5. `gary plugin check` passes on the scaffolded plugin and leaves zero extra files behind
    let sample_dir = tmp.join("plugins").join("user.sample");
    let before_entries: Vec<String> = fs::read_dir(&sample_dir)
        .expect("readdir")
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    let checked = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "check", "user.sample"])
        .output()
        .expect("plugin check");
    assert!(
        checked.status.success(),
        "plugin check failed: {}",
        String::from_utf8_lossy(&checked.stdout)
    );
    let check_json: serde_json::Value =
        serde_json::from_slice(&checked.stdout).expect("check JSON");
    assert_eq!(check_json["ok"], true);
    assert_eq!(check_json["pluginId"], "user.sample");
    assert_eq!(
        check_json["slotsChecked"],
        serde_json::json!(["user.sample/bar-widget"])
    );
    let after_entries: Vec<String> = fs::read_dir(&sample_dir)
        .expect("readdir after")
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    assert_eq!(
        before_entries, after_entries,
        "plugin check must never write files into the plugin directory"
    );

    // 6. `gary plugin check` catches undeclared @gary/<cap> imports
    fs::write(
        sample_dir.join("index.tsx"),
        "import * as audio from \"@gary/audio\";\nexport function render() { return <text>{String(audio.snapshot().muted)}</text>; }\n",
    )
    .expect("write undeclared cap");
    let bad_cap = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "check", "user.sample", "--no-typecheck"])
        .output()
        .expect("plugin check bad cap");
    assert!(!bad_cap.status.success());
    let bad_cap_json: serde_json::Value =
        serde_json::from_slice(&bad_cap.stdout).expect("bad cap JSON");
    assert_eq!(bad_cap_json["ok"], false);
    assert!(
        bad_cap_json["errors"]
            .as_array()
            .expect("errors")
            .iter()
            .any(|e| e
                .as_str()
                .unwrap_or("")
                .contains("not listed in manifest.uses"))
    );

    // 7. `gary plugin check` catches render-time runtime errors
    fs::write(
        sample_dir.join("index.tsx"),
        "export function render() { throw new Error(\"boom-in-render\"); }\n",
    )
    .expect("write render crash");
    let bad_render = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "check", "user.sample", "--no-typecheck"])
        .output()
        .expect("plugin check bad render");
    assert!(!bad_render.status.success());
    let bad_render_json: serde_json::Value =
        serde_json::from_slice(&bad_render.stdout).expect("bad render JSON");
    assert_eq!(bad_render_json["ok"], false);
    assert!(
        bad_render_json["errors"]
            .as_array()
            .expect("errors")
            .iter()
            .any(|e| e.as_str().unwrap_or("").contains("boom-in-render"))
    );

    drop(fs::remove_dir_all(tmp));
}

fn temp_dir(tag: &str) -> PathBuf {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("gary-cli-{tag}-{}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&tmp).is_ok());
    tmp
}

fn write_package(dir: &Path, plugin_id: &str, plugin_name: &str) {
    let plugin_dir = dir.join(plugin_id);
    assert!(fs::create_dir_all(&plugin_dir).is_ok());
    assert!(
        fs::write(
            plugin_dir.join("manifest.json"),
            serde_json::json!({
                "schemaVersion": 2,
                "id": plugin_id,
                "name": plugin_name,
                "kinds": ["bar-widget"],
                "entryPoints": { "bar-widget": "index.tsx" }
            })
            .to_string(),
        )
        .is_ok(),
        "write manifest"
    );
    assert!(
        fs::write(
            plugin_dir.join("index.tsx"),
            "export function render() { return <text>ok</text>; }\n",
        )
        .is_ok(),
        "write entry"
    );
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
fn plugin_sync_removes_old_package_before_conflicting_ownership_install() {
    let bin = env!("CARGO_BIN_EXE_gary");
    let tmp = temp_dir("sync-swap");
    let pkg_a = tmp.join("pkg-a");
    let pkg_b = tmp.join("pkg-b");
    write_package(&pkg_a, "ext.shared", "Shared A");
    write_package(&pkg_b, "ext.shared", "Shared B");

    let installed_a = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "install"])
        .arg(&pkg_a)
        .output()
        .expect("install pkg a");
    assert!(
        installed_a.status.success(),
        "install pkg a failed: {}",
        String::from_utf8_lossy(&installed_a.stderr)
    );
    let installed_a_json: serde_json::Value =
        serde_json::from_slice(&installed_a.stdout).expect("install JSON");
    let identity_a = installed_a_json["installed"]
        .as_str()
        .expect("identity a")
        .to_owned();

    let canonical_b = fs::canonicalize(&pkg_b).expect("canonical pkg b");
    let source_b = format!("path:{}", canonical_b.display());
    let shell_path = tmp.join("shell.json");
    let mut shell: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&shell_path).expect("read shell.json"))
            .expect("parse shell.json");
    shell["packages"] = serde_json::json!([source_b.clone()]);
    fs::write(
        &shell_path,
        serde_json::to_string_pretty(&shell).expect("serialize"),
    )
    .expect("write shell.json");

    let synced = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "sync"])
        .output()
        .expect("plugin sync");
    assert!(
        synced.status.success(),
        "plugin sync failed: {}",
        String::from_utf8_lossy(&synced.stderr)
    );
    let sync_json: serde_json::Value = serde_json::from_slice(&synced.stdout).expect("sync JSON");
    assert_eq!(sync_json["installed"], 1);
    assert_eq!(sync_json["removed"], 1);
    assert_eq!(sync_json["upToDate"], false);

    let registry_path = tmp.join("support").join("packages").join("registry.json");
    let registry: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&registry_path).expect("read registry.json"))
            .expect("parse registry.json");
    let packages = registry["packages"]
        .as_object()
        .expect("registry packages object");
    assert_eq!(packages.len(), 1);
    assert!(!packages.contains_key(&identity_a));
    assert!(packages.contains_key(&source_b));

    let listed = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "list"])
        .output()
        .expect("plugin list");
    assert!(listed.status.success());
    let listed_json: serde_json::Value = serde_json::from_slice(&listed.stdout).expect("list JSON");
    assert_eq!(listed_json["packages"][0]["source"], source_b);

    drop(fs::remove_dir_all(tmp));
}

#[test]
fn plugin_install_rejects_invalid_shell_json_and_rolls_back_failed_config_write() {
    let bin = env!("CARGO_BIN_EXE_gary");

    let invalid_tmp = temp_dir("install-invalid-shell");
    let pkg_a = invalid_tmp.join("pkg-invalid");
    write_package(&pkg_a, "ext.invalid", "Invalid Shell");
    fs::write(invalid_tmp.join("shell.json"), "{ not valid json").expect("write invalid shell");
    let failed_invalid = Command::new(bin)
        .args(["--config-dir"])
        .arg(&invalid_tmp)
        .args(["plugin", "install"])
        .arg(&pkg_a)
        .output()
        .expect("install with invalid shell");
    assert!(!failed_invalid.status.success());
    let registry_invalid = invalid_tmp
        .join("support")
        .join("packages")
        .join("registry.json");
    assert!(
        !registry_invalid.exists(),
        "invalid shell.json must fail before mutating package store"
    );
    drop(fs::remove_dir_all(invalid_tmp));

    let rollback_tmp = temp_dir("install-rollback");
    let pkg_b = rollback_tmp.join("pkg-rollback");
    write_package(&pkg_b, "ext.rollback", "Rollback");
    fs::create_dir_all(rollback_tmp.join("shell.json.lock")).expect("create blocking lock dir");
    let failed_write = Command::new(bin)
        .args(["--config-dir"])
        .arg(&rollback_tmp)
        .args(["plugin", "install"])
        .arg(&pkg_b)
        .output()
        .expect("install with blocked shell write");
    assert!(
        !failed_write.status.success(),
        "shell.json write failure must fail install"
    );
    let listed = Command::new(bin)
        .args(["--config-dir"])
        .arg(&rollback_tmp)
        .args(["plugin", "list"])
        .output()
        .expect("plugin list after rollback");
    assert!(listed.status.success());
    let listed_json: serde_json::Value = serde_json::from_slice(&listed.stdout).expect("list JSON");
    assert_eq!(
        listed_json["packages"].as_array().map(Vec::len),
        Some(0),
        "package store install must be rolled back when shell.json write fails"
    );
    drop(fs::remove_dir_all(rollback_tmp));
}

#[test]
fn plugin_remove_missing_and_corrupt_listing_and_failed_restore_exit_with_error() {
    let bin = env!("CARGO_BIN_EXE_gary");
    let tmp = temp_dir("strict-errors");

    let missing_spec = format!("path:{}", tmp.join("never-installed").display());
    let removed = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "remove", &missing_spec])
        .output()
        .expect("remove missing");
    assert!(!removed.status.success());
    assert_eq!(removed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&removed.stderr).contains("not found"));

    let packages_dir = tmp.join("support").join("packages");
    fs::create_dir_all(&packages_dir).expect("create packages dir");
    let registry_path = packages_dir.join("registry.json");
    fs::write(&registry_path, "{ corrupt registry").expect("write corrupt registry");
    let corrupt_list = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "list"])
        .output()
        .expect("list corrupt registry");
    assert!(!corrupt_list.status.success());
    assert_eq!(corrupt_list.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&corrupt_list.stderr).contains("registry"));
    fs::remove_file(&registry_path).expect("remove corrupt registry");

    let bad_plugin = tmp.join("plugins").join("bad.manifest");
    fs::create_dir_all(&bad_plugin).expect("create bad plugin dir");
    fs::write(bad_plugin.join("manifest.json"), "{ bad manifest").expect("write bad manifest");
    let discovery_fail = Command::new(bin)
        .args(["--config-dir"])
        .arg(&tmp)
        .args(["plugin", "list"])
        .output()
        .expect("list discovery failure");
    assert!(!discovery_fail.status.success());
    assert_eq!(discovery_fail.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&discovery_fail.stderr).contains("manifest"));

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
