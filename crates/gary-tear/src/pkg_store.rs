use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::PackageSource;
use gary_pkg::store::STORE_LOCK_FILE;
use gary_pkg::{InstalledRegistry, PackageStore, discover_plugins};
use gary_types::PluginOrigin;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

static NEXT_PKG_DIR: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum PkgAction {
    InstallValid { pkg: String, plugin_id: String },
    InstallSymlink { pkg: String },
    InstallMissingEntry { pkg: String },
    InstallTraversalEntry { pkg: String },
    Remove { pkg: String },
    ReloadAndDiscover,
}

pub struct PkgApp {
    root: PathBuf,
    store: PackageStore,
    registry: InstalledRegistry,
    outside_file: PathBuf,
}

impl PkgApp {
    fn open() -> Result<Self, Failure> {
        let id = NEXT_PKG_DIR.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("gary-tear-pkg-{}-{id}", std::process::id()));
        let store_dir = root.join("store");
        fs::create_dir_all(&store_dir).map_err(|e| Failure::assert("mkdir", e.to_string()))?;
        let outside_file = root.join("outside.ts");
        fs::write(&outside_file, "export const secret = 1;")
            .map_err(|e| Failure::assert("write-outside", e.to_string()))?;
        Ok(Self {
            root,
            store: PackageStore::new(store_dir),
            registry: InstalledRegistry::new(),
            outside_file,
        })
    }

    fn make_src_dir(&self, pkg: &str) -> Result<PathBuf, Failure> {
        let dir = self.root.join("sources").join(pkg);
        if dir.exists() {
            fs::remove_dir_all(&dir).map_err(|e| Failure::assert("rm-src", e.to_string()))?;
        }
        fs::create_dir_all(&dir).map_err(|e| Failure::assert("mk-src", e.to_string()))?;
        Ok(dir)
    }

    fn apply(&mut self, action: PkgAction) -> Result<Value, Failure> {
        match action {
            PkgAction::InstallValid { pkg, plugin_id } => {
                let src = self.make_src_dir(&pkg)?;
                fs::write(
                    src.join("manifest.json"),
                    format!(
                        r#"{{
                            "schemaVersion": 2,
                            "id": "{plugin_id}",
                            "name": "Pkg {pkg}",
                            "kinds": ["service"],
                            "entryPoints": {{ "service": "svc.ts" }}
                        }}"#
                    ),
                )
                .map_err(|e| Failure::assert("write-mf", e.to_string()))?;
                fs::write(src.join("svc.ts"), "export function ok() { return true; }")
                    .map_err(|e| Failure::assert("write-ep", e.to_string()))?;
                let ps = PackageSource::Path(src.display().to_string());
                let pid_owned = gary_types::PluginId::parse(&plugin_id)
                    .map_err(|e| Failure::assert("pid", e.to_string()))?;
                let target_id = ps.identity();
                let owned_by_other = self
                    .registry
                    .packages
                    .iter()
                    .any(|(k, p)| k != target_id.as_str() && p.plugins.contains(&pid_owned));
                let res = self.store.install_local_path(&ps, &mut self.registry);
                match (owned_by_other, res) {
                    (true, Ok(_)) => Err(Failure::assert(
                        "duplicate-plugin-id-accepted",
                        format!("installed duplicate plugin id {plugin_id} from {pkg}"),
                    )),
                    (true, Err(_)) => Ok(json!({ "rejected": "duplicate-plugin-id" })),
                    (false, Ok(_)) => Ok(json!({ "installed": pkg })),
                    (false, Err(e)) => Err(Failure::assert(
                        "valid-install-failed",
                        format!("valid package {pkg} failed to install: {e}"),
                    )),
                }
            }
            PkgAction::InstallSymlink { pkg } => {
                let src = self.make_src_dir(&pkg)?;
                fs::write(
                    src.join("manifest.json"),
                    r#"{
                        "schemaVersion": 2,
                        "id": "evil.sym",
                        "name": "Evil Sym",
                        "kinds": ["service"],
                        "entryPoints": { "service": "svc.ts" }
                    }"#,
                )
                .map_err(|e| Failure::assert("write-mf", e.to_string()))?;
                #[cfg(unix)]
                std::os::unix::fs::symlink(&self.outside_file, src.join("svc.ts"))
                    .map_err(|e| Failure::assert("symlink", e.to_string()))?;
                let ps = PackageSource::Path(src.display().to_string());
                if self
                    .store
                    .install_local_path(&ps, &mut self.registry)
                    .is_ok()
                {
                    return Err(Failure::assert(
                        "symlink-accepted",
                        format!("package {pkg} with symlink was installed"),
                    ));
                }
                Ok(json!({ "rejected": "symlink" }))
            }
            PkgAction::InstallMissingEntry { pkg } => {
                let src = self.make_src_dir(&pkg)?;
                fs::write(
                    src.join("manifest.json"),
                    r#"{
                        "schemaVersion": 2,
                        "id": "bad.missing",
                        "name": "Bad Missing",
                        "kinds": ["service"],
                        "entryPoints": { "service": "missing.ts" }
                    }"#,
                )
                .map_err(|e| Failure::assert("write-mf", e.to_string()))?;
                let ps = PackageSource::Path(src.display().to_string());
                if self
                    .store
                    .install_local_path(&ps, &mut self.registry)
                    .is_ok()
                {
                    return Err(Failure::assert(
                        "missing-entry-accepted",
                        format!("package {pkg} with missing entry point was installed"),
                    ));
                }
                Ok(json!({ "rejected": "missing-entry" }))
            }
            PkgAction::InstallTraversalEntry { pkg } => {
                let src = self.make_src_dir(&pkg)?;
                // Create a file right outside the staged directory (`../outside.ts` relative to store/pkg-xxx/ -> store/outside.ts)
                // or even `../../outside.ts` which points to `self.outside_file`!
                fs::write(
                    src.join("manifest.json"),
                    r#"{
                        "schemaVersion": 2,
                        "id": "evil.trav",
                        "name": "Evil Traversal",
                        "kinds": ["service"],
                        "entryPoints": { "service": "../../outside.ts" }
                    }"#,
                )
                .map_err(|e| Failure::assert("write-mf", e.to_string()))?;
                let ps = PackageSource::Path(src.display().to_string());
                if self
                    .store
                    .install_local_path(&ps, &mut self.registry)
                    .is_ok()
                {
                    return Err(Failure::assert(
                        "traversal-entry-accepted",
                        format!(
                            "package {pkg} with ../ entry point escaped package root and installed"
                        ),
                    ));
                }
                Ok(json!({ "rejected": "traversal" }))
            }
            PkgAction::Remove { pkg } => {
                let src = self.root.join("sources").join(&pkg);
                let id = PackageSource::Path(src.display().to_string()).identity();
                let removed = self
                    .store
                    .remove_by_identity(id.as_str(), &mut self.registry)
                    .map_err(|e| Failure::assert("remove-failed", e.to_string()))?;
                Ok(json!({ "removed": removed }))
            }
            PkgAction::ReloadAndDiscover => {
                let loaded = self
                    .store
                    .load_registry()
                    .map_err(|e| Failure::assert("load-registry-failed", e.to_string()))?;
                if loaded != self.registry {
                    return Err(Failure::assert(
                        "registry-disk-drift",
                        "in-memory registry diverged from disk registry.json",
                    ));
                }
                let discovered = discover_plugins(self.store.root(), PluginOrigin::User)
                    .map_err(|e| Failure::assert("discover-failed", e.to_string()))?;
                Ok(json!({ "discovered": discovered.len() }))
            }
        }
    }
}

impl Drop for PkgApp {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.root));
    }
}

struct PkgHost;

impl Host for PkgHost {
    type App = PkgApp;
    type Action = PkgAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<PkgApp, Failure> {
        PkgApp::open()
    }

    fn act(&self, app: &mut PkgApp, action: PkgAction, _ctx: &HostCtx) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &PkgApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({ "packages": app.registry.packages.len() }))
    }
}

pub struct PkgStoreTest;

impl Test for PkgStoreTest {
    type State = ();
    type Action = PkgAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "pkg-store".to_owned(),
            description: Some(
                "PackageStore atomic staging, symlink & traversal rejection, rollback, and zero orphan dirs"
                    .to_owned(),
            ),
            max_steps: Some(14),
            bug: None,
            services: None,
            hosts: vec!["pkg".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("pkg", PkgHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<PkgAction>> {
        vec![
            Choice::exact(PkgAction::InstallValid {
                pkg: "pkg-a".to_owned(),
                plugin_id: "user.alpha".to_owned(),
            })
            .weight(3),
            Choice::exact(PkgAction::InstallValid {
                pkg: "pkg-b".to_owned(),
                plugin_id: "user.beta".to_owned(),
            })
            .weight(2),
            // Same plugin_id from a different package!
            Choice::exact(PkgAction::InstallValid {
                pkg: "pkg-b".to_owned(),
                plugin_id: "user.alpha".to_owned(),
            }),
            Choice::exact(PkgAction::InstallSymlink {
                pkg: "pkg-a".to_owned(),
            }),
            Choice::exact(PkgAction::InstallMissingEntry {
                pkg: "pkg-a".to_owned(),
            }),
            Choice::exact(PkgAction::InstallTraversalEntry {
                pkg: "pkg-a".to_owned(),
            }),
            Choice::exact(PkgAction::Remove {
                pkg: "pkg-a".to_owned(),
            })
            .weight(2),
            Choice::exact(PkgAction::Remove {
                pkg: "pkg-b".to_owned(),
            }),
            Choice::exact(PkgAction::ReloadAndDiscover).weight(2),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: PkgAction) -> Result<(), Failure> {
        w.send("pkg", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<PkgApp>("pkg");
        let on_disk = app
            .store
            .load_registry()
            .map_err(|e| Failure::assert("registry-valid", e.to_string()))?;

        // 1. Every registered package directory must exist on disk.
        let mut registered_dirs = BTreeSet::new();
        for pkg in on_disk.packages.values() {
            registered_dirs.insert(pkg.store_dir_name.clone());
            let dir = app.store.root().join(&pkg.store_dir_name);
            if !dir.is_dir() {
                return Err(Failure::assert(
                    "registered-dir-exists",
                    format!("registered dir {} missing on disk", pkg.store_dir_name),
                ));
            }
        }

        // 2. No orphan pkg-* directories and no leftover .staging-*/.backup-*/.registry.*.tmp files!
        if let Ok(rd) = fs::read_dir(app.store.root()) {
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == "registry.json" || name == STORE_LOCK_FILE {
                    continue;
                }
                if name.starts_with(".staging-")
                    || name.starts_with(".backup-")
                    || name.starts_with(".registry.")
                {
                    return Err(Failure::assert(
                        "no-leftover-temp",
                        format!("leftover temp entry in store: {name}"),
                    ));
                }
                if !registered_dirs.contains(&name) {
                    return Err(Failure::assert(
                        "no-orphan-store-dir",
                        format!("unregistered directory in store: {name}"),
                    ));
                }
            }
        }

        Ok(())
    }
}
