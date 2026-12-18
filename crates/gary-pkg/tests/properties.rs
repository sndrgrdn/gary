#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::{PackageSource, generators as cg};
use gary_pkg::{InstalledPackage, InstalledRegistry, PackageStore, StoreError, plan_sync};
use hegel::{TestCase, generators as gs};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

fn temp_dir(tag: &str) -> PathBuf {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("gary-pkg-test-{}-{tag}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&dir).is_ok());
    dir
}

#[hegel::test]
fn plan_sync_is_idempotent_after_applying_plan(tc: TestCase) {
    let n_desired = tc.draw(gs::integers::<usize>().min_value(0).max_value(6));
    let mut desired = Vec::with_capacity(n_desired);
    for _ in 0..n_desired {
        desired.push(tc.draw(cg::package_sources()));
    }

    let n_inst = tc.draw(gs::integers::<usize>().min_value(0).max_value(6));
    let mut registry = InstalledRegistry::new();
    for i in 0..n_inst {
        let src = tc.draw(cg::package_sources());
        let id = src.identity();
        registry.insert(
            &id,
            InstalledPackage {
                source: src,
                store_dir_name: format!("pkg-{i}"),
                plugins: BTreeSet::new(),
            },
        );
    }
    registry.check_invariants().expect("initial invariants");

    let plan = plan_sync(&desired, &registry);
    for id in &plan.to_remove {
        registry.packages.remove(id);
    }
    for (idx, src) in plan
        .to_install
        .iter()
        .chain(plan.to_update.iter())
        .enumerate()
    {
        let id = src.identity();
        registry.insert(
            &id,
            InstalledPackage {
                source: src.clone(),
                store_dir_name: format!("pkg-applied-{idx}"),
                plugins: BTreeSet::new(),
            },
        );
    }
    registry.check_invariants().expect("post-apply invariants");

    let second = plan_sync(&desired, &registry);
    assert!(
        second.is_empty(),
        "expected empty second plan, got {second:?}"
    );
}

#[test]
fn local_path_install_rejects_symlinks_and_corrupt_registry_and_cleans_staging() {
    let base = temp_dir("adversarial");
    let src_dir = base.join("src-plugin");
    let store_dir = base.join("store");
    fs::create_dir_all(&src_dir).expect("mkdir");
    fs::write(
        src_dir.join("manifest.json"),
        r#"{
            "schemaVersion": 2,
            "id": "user.hello",
            "kinds": ["bar-widget"],
            "entryPoints": { "bar-widget": "widget.tsx" }
        }"#,
    )
    .expect("write manifest");
    fs::write(
        src_dir.join("widget.tsx"),
        "export default () => <text>hi</text>;",
    )
    .expect("write");

    let store = PackageStore::new(&store_dir);
    let mut reg = store.load_registry().expect("empty registry");
    let src = PackageSource::parse(&format!("path:{}", src_dir.display())).expect("source");

    // Symlink loop must be rejected immediately without stack overflow and leave no staging dirs.
    symlink(&src_dir, src_dir.join("loop")).expect("symlink");
    let err = store.install_local_path(&src, &mut reg);
    assert!(matches!(err, Err(StoreError::SymlinkNotAllowed(_))));
    assert!(reg.packages.is_empty());
    drop(fs::remove_file(src_dir.join("loop")));

    // Valid install succeeds and survives reload.
    let installed = store.install_local_path(&src, &mut reg).expect("install");
    assert_eq!(installed.plugins.len(), 1);
    assert_eq!(store.load_registry().expect("reload"), reg);

    // Corrupt registry with store_dir_name = "." or "../victim" must be rejected on load!
    for evil in [".", "..", "../escape", "/tmp/evil", "registry.json"] {
        let bad = serde_json::json!({
            "packages": {
                src.identity().as_str(): {
                    "source": src.to_string(),
                    "storeDirName": evil,
                    "plugins": []
                }
            }
        });
        fs::write(store.registry_path(), bad.to_string()).expect("write evil");
        assert!(
            matches!(store.load_registry(), Err(StoreError::CorruptRegistry(_))),
            "must reject evil store_dir_name {evil:?}"
        );
    }

    // Restore valid registry and remove cleanly.
    store.save_registry(&reg).expect("restore");
    assert!(
        store
            .remove_by_identity(src.identity().as_str(), &mut reg)
            .expect("remove")
    );
    assert!(!store_dir.join(&installed.store_dir_name).exists());
    drop(fs::remove_dir_all(base));
}
