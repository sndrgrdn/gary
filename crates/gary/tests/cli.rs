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
