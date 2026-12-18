//! Pure package sync planning and lockfile state (`InstalledRegistry`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

use gary_config::{PackageIdentity, PackageSource};
use gary_types::{InvariantViolation, PluginId, ensure};
use serde::{Deserialize, Serialize};

/// Returns true iff `name` is a safe single normal directory name inside the package store.
#[must_use]
pub fn is_safe_store_dir_name(name: &str) -> bool {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name == "registry.json"
        || name.starts_with('.')
        || name.contains('/')
        || name.contains('\\')
        || name.chars().any(char::is_control)
    {
        return false;
    }
    let mut comps = Path::new(name).components();
    matches!(comps.next(), Some(Component::Normal(_))) && comps.next().is_none()
}

/// Record of one installed plugin package on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstalledPackage {
    pub source: PackageSource,
    pub store_dir_name: String,
    pub plugins: BTreeSet<PluginId>,
}

/// Deterministic registry of all packages installed inside Gary's managed store.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstalledRegistry {
    pub packages: BTreeMap<String, InstalledPackage>,
}

impl InstalledRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, id: &PackageIdentity, pkg: InstalledPackage) {
        self.packages.insert(id.as_str().to_owned(), pkg);
    }

    pub fn remove(&mut self, id: &PackageIdentity) -> Option<InstalledPackage> {
        self.packages.remove(id.as_str())
    }

    #[must_use]
    pub fn get(&self, id: &PackageIdentity) -> Option<&InstalledPackage> {
        self.packages.get(id.as_str())
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let mut seen_dirs = BTreeSet::new();
        let mut seen_plugins = BTreeSet::new();
        for (key, pkg) in &self.packages {
            ensure(
                pkg.source.identity().as_str() == key,
                "InstalledRegistry",
                || {
                    format!(
                        "key {key} disagrees with source identity {}",
                        pkg.source.identity()
                    )
                },
            )?;
            ensure(
                is_safe_store_dir_name(&pkg.store_dir_name),
                "InstalledRegistry",
                || format!("unsafe store_dir_name {:?}", pkg.store_dir_name),
            )?;
            ensure(
                seen_dirs.insert(pkg.store_dir_name.as_str()),
                "InstalledRegistry",
                || format!("duplicate store_dir_name {:?}", pkg.store_dir_name),
            )?;
            for pid in &pkg.plugins {
                ensure(
                    seen_plugins.insert(pid.as_str()),
                    "InstalledRegistry",
                    || format!("duplicate plugin id {pid} across installed packages"),
                )?;
            }
        }
        Ok(())
    }
}

/// Deterministic diff computed between configured `shell.json` packages and installed packages.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncPlan {
    pub to_install: Vec<PackageSource>,
    pub to_update: Vec<PackageSource>,
    pub to_remove: Vec<String>,
}

impl SyncPlan {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.to_install.is_empty() && self.to_update.is_empty() && self.to_remove.is_empty()
    }
}

/// Computes which packages to install, update (same identity, changed spec/ref/version), or prune.
#[must_use]
pub fn plan_sync(desired: &[PackageSource], installed: &InstalledRegistry) -> SyncPlan {
    let mut desired_by_id: BTreeMap<String, PackageSource> = BTreeMap::new();
    for src in desired {
        desired_by_id
            .entry(src.identity().as_str().to_owned())
            .or_insert_with(|| src.clone());
    }

    let mut to_install = Vec::new();
    let mut to_update = Vec::new();
    for (id, src) in &desired_by_id {
        match installed.packages.get(id) {
            None => to_install.push(src.clone()),
            Some(existing) if existing.source != *src => to_update.push(src.clone()),
            Some(_) => {}
        }
    }

    let mut to_remove = Vec::new();
    for id in installed.packages.keys() {
        if !desired_by_id.contains_key(id) {
            to_remove.push(id.clone());
        }
    }

    SyncPlan {
        to_install,
        to_update,
        to_remove,
    }
}
