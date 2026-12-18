#![forbid(unsafe_code)]

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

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

    drop(fs::remove_dir_all(tmp));
}
