#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};

use gary_config::PackageSource;
use gary_pkg::store::stable_dir_name;
use gary_pkg::{
    InstalledPackage, InstalledRegistry, PackageStore, StoreError, discover_plugins, plan_sync,
};
use gary_types::PluginOrigin;
use tear_pbt::prelude::*;

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

fn temp_dir(tag: &str) -> PathBuf {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("gary-pkg-test-{}-{tag}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&dir).is_ok());
    dir
}

fn package_source_gen() -> Gen<PackageSource> {
    let git = gens::tuple((
        gens::constant_from([
            "github.com/sndrgrdn/gary-plugins",
            "github.com/anomalyco/widgets",
        ]),
        gens::option(gens::constant_from(["main", "v1.0.0", "dev"])),
    ))
    .map(|(repo, rf)| PackageSource::Git {
        repo: repo.to_owned(),
        reference: rf.map(str::to_owned),
    });
    let npm = gens::tuple((
        gens::constant_from(["gary-clock", "@gary/widgets"]),
        gens::option(gens::constant_from(["1.0.0", "latest"])),
    ))
    .map(|(n, v)| PackageSource::Npm {
        name: n.to_owned(),
        version: v.map(str::to_owned),
    });
    let path = gens::constant_from(["/tmp/plug-a", "./local/widgets"])
        .map(|d| PackageSource::Path(d.to_owned()));
    gens::tuple((gens::u8_range(0..=2), git, npm, path)).map(|(tag, g, n, p)| match tag {
        0 => g,
        1 => n,
        _ => p,
    })
}

#[tear_pbt::test]
fn plan_sync_is_idempotent_after_applying_plan() {
    property(
        gens::tuple((
            gens::vec(package_source_gen(), 0..=6),
            gens::vec(package_source_gen(), 0..=6),
        )),
        |_cx, (desired, initial)| {
            let mut registry = InstalledRegistry::new();
            for (i, src) in initial.into_iter().enumerate() {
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
            prop_assert!(registry.check_invariants().is_ok());

            let plan = plan_sync(&desired, &registry);
            for id in &plan.to_remove {
                registry.packages.remove(id.as_str());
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
            prop_assert!(registry.check_invariants().is_ok());

            let second = plan_sync(&desired, &registry);
            prop_assert!(
                second.is_empty(),
                "expected empty second plan, got {second:?}"
            );
        },
    )
    .check();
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

    symlink(&src_dir, src_dir.join("loop")).expect("symlink");
    let err = store.install_local_path(&src, &mut reg);
    assert!(matches!(err, Err(StoreError::SymlinkNotAllowed(_))));
    assert!(reg.packages.is_empty());
    drop(fs::remove_file(src_dir.join("loop")));

    let installed = store.install_local_path(&src, &mut reg).expect("install");
    assert_eq!(installed.plugins.len(), 1);
    assert_eq!(store.load_registry().expect("reload"), reg);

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

    store.save_registry(&reg).expect("restore");
    assert!(
        store
            .remove_by_identity(src.identity().as_str(), &mut reg)
            .expect("remove")
    );
    assert!(!store_dir.join(&installed.store_dir_name).exists());
    drop(fs::remove_dir_all(base));
}

fn write_local_package(dir: &Path, plugin_id: &str) {
    fs::create_dir_all(dir).expect("mkdir package");
    fs::write(
        dir.join("manifest.json"),
        format!(
            r#"{{
                "schemaVersion": 2,
                "id": "{plugin_id}",
                "kinds": ["bar-widget"],
                "entryPoints": {{ "bar-widget": "widget.tsx" }}
            }}"#
        ),
    )
    .expect("write manifest");
    fs::write(
        dir.join("widget.tsx"),
        "export default () => <text>hi</text>;",
    )
    .expect("write entry");
}

#[test]
fn discovery_skips_dot_prefixed_store_entries() {
    let base = temp_dir("discovery-dot");
    let store_dir = base.join("store");
    fs::create_dir_all(&store_dir).expect("mkdir store");
    for hidden in [
        ".staging-pkg-1-1-1",
        ".backup-pkg-2-1-1",
        ".trash-pkg-3-1-1",
    ] {
        write_local_package(&store_dir.join(hidden), "user.hidden");
    }
    fs::write(store_dir.join(".DS_Store"), "junk").expect("write ds store");
    write_local_package(&store_dir.join("pkg-real"), "user.real");

    let found = discover_plugins(&store_dir, PluginOrigin::User).expect("discover");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].manifest.id.as_str(), "user.real");
    drop(fs::remove_dir_all(base));
}

#[test]
fn concurrent_installs_and_removes_keep_registry_valid() {
    const THREADS: usize = 6;
    let base = temp_dir("concurrent");
    let store = PackageStore::new(base.join("store"));
    let mut sources = Vec::new();
    for i in 0..THREADS {
        let src = base.join(format!("src-{i}"));
        write_local_package(&src, &format!("user.p{i}"));
        sources.push(PackageSource::Path(src.display().to_string()));
    }

    let barrier = Arc::new(Barrier::new(THREADS));
    let mut handles = Vec::new();
    for src in &sources {
        let store = store.clone();
        let barrier = Arc::clone(&barrier);
        let src = src.clone();
        handles.push(std::thread::spawn(move || {
            let mut registry = store.load_registry().expect("load registry");
            barrier.wait();
            store
                .install_local_path(&src, &mut registry)
                .expect("install");
        }));
    }
    for handle in handles {
        handle.join().expect("join install");
    }

    let registry = store.load_registry().expect("load after installs");
    assert_eq!(registry.packages.len(), THREADS);
    for src in &sources {
        assert!(registry.get(&src.identity()).is_some());
    }

    let barrier = Arc::new(Barrier::new(THREADS));
    let mut handles = Vec::new();
    for src in &sources {
        let store = store.clone();
        let barrier = Arc::clone(&barrier);
        let id = src.identity().as_str().to_owned();
        handles.push(std::thread::spawn(move || {
            let mut registry = store.load_registry().expect("load registry");
            barrier.wait();
            let removed = store
                .remove_by_identity(&id, &mut registry)
                .expect("remove");
            assert!(removed);
        }));
    }
    for handle in handles {
        handle.join().expect("join remove");
    }

    let registry = store.load_registry().expect("load after removes");
    assert!(registry.packages.is_empty());
    drop(fs::remove_dir_all(base));
}

#[test]
fn reconcile_cleans_crash_artifacts_and_recovers_backup() {
    let base = temp_dir("reconcile");
    let store_dir = base.join("store");
    let store = PackageStore::new(&store_dir);
    fs::create_dir_all(&store_dir).expect("mkdir store");

    let staging = store_dir.join(".staging-pkg-dead-111-1");
    write_local_package(&staging, "user.staged");
    let trash = store_dir.join(".trash-pkg-dead-222-2");
    write_local_package(&trash, "user.trashed");
    let tmp_registry = store_dir.join(".registry.999-1.tmp");
    fs::write(&tmp_registry, "partial").expect("write tmp registry");

    let src = base.join("src-recovered");
    write_local_package(&src, "user.recovered");
    let source = PackageSource::Path(src.display().to_string());
    let target_name = stable_dir_name(&source.identity());
    let backup = store_dir.join(format!(".backup-{target_name}-333-3"));
    write_local_package(&backup, "user.recovered");

    let existing_name = "pkg-existing";
    let existing = store_dir.join(existing_name);
    write_local_package(&existing, "user.existing");
    let stale_backup = store_dir.join(format!(".backup-{existing_name}-444-4"));
    write_local_package(&stale_backup, "user.existing");

    store.load_registry().expect("load reconciles");

    assert!(!staging.exists());
    assert!(!trash.exists());
    assert!(!tmp_registry.exists());
    assert!(!backup.exists());
    assert!(!stale_backup.exists());
    assert!(store_dir.join(&target_name).join("manifest.json").is_file());
    assert!(existing.join("manifest.json").is_file());

    let found = discover_plugins(&store_dir, PluginOrigin::User).expect("discover");
    assert_eq!(found.len(), 2);
    drop(fs::remove_dir_all(base));
}
