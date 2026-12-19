//! Pure package sync planning and lockfile state (`InstalledRegistry`).

use std::borrow::Borrow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::Deref;
use std::path::{Component, Path};

use gary_config::{PackageIdentity, PackageSource};
use gary_types::{InvariantViolation, PluginId, ensure};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Deserializer, Serialize};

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

/// Typed map key wrapping a validated `PackageIdentity` while serializing as its identity string.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackageKey(PackageIdentity);

impl PackageKey {
    #[must_use]
    pub fn new(identity: PackageIdentity) -> Self {
        Self(identity)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    #[must_use]
    pub fn identity(&self) -> &PackageIdentity {
        &self.0
    }
}

impl Deref for PackageKey {
    type Target = PackageIdentity;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<str> for PackageKey {
    fn as_ref(&self) -> &str {
        self.0.as_str()
    }
}

impl Borrow<str> for PackageKey {
    fn borrow(&self) -> &str {
        self.0.as_str()
    }
}

impl Borrow<PackageIdentity> for PackageKey {
    fn borrow(&self) -> &PackageIdentity {
        &self.0
    }
}

impl fmt::Display for PackageKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl PartialEq<str> for PackageKey {
    fn eq(&self, other: &str) -> bool {
        self.0.as_str() == other
    }
}

impl PartialEq<&str> for PackageKey {
    fn eq(&self, other: &&str) -> bool {
        self.0.as_str() == *other
    }
}

impl PartialEq<PackageIdentity> for PackageKey {
    fn eq(&self, other: &PackageIdentity) -> bool {
        self.0 == *other
    }
}

impl Serialize for PackageKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0.as_str())
    }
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
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledRegistry {
    #[serde(serialize_with = "serialize_packages")]
    pub packages: BTreeMap<PackageKey, InstalledPackage>,
}

fn serialize_packages<S: Serializer>(
    packages: &BTreeMap<PackageKey, InstalledPackage>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mut map = serializer.serialize_map(Some(packages.len()))?;
    for (key, pkg) in packages {
        map.serialize_entry(key.as_str(), pkg)?;
    }
    map.end()
}

impl<'de> Deserialize<'de> for InstalledRegistry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Wire {
            packages: BTreeMap<String, InstalledPackage>,
        }

        let wire = Wire::deserialize(deserializer)?;
        let mut packages = BTreeMap::new();
        for (key, pkg) in wire.packages {
            let identity = pkg.source.identity();
            if identity.as_str() != key {
                return Err(serde::de::Error::custom(format!(
                    "registry key {key} disagrees with source identity {identity}"
                )));
            }
            packages.insert(PackageKey::new(identity), pkg);
        }
        Ok(Self { packages })
    }
}

impl InstalledRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, id: &PackageIdentity, pkg: InstalledPackage) {
        self.packages.insert(PackageKey::new(id.clone()), pkg);
    }

    pub fn remove(&mut self, id: &PackageIdentity) -> Option<InstalledPackage> {
        self.packages.remove(id)
    }

    #[must_use]
    pub fn get(&self, id: &PackageIdentity) -> Option<&InstalledPackage> {
        self.packages.get(id)
    }

    /// Validates key/source agreement, safe unique store directories, and unique plugin ownership.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let mut seen_dirs = BTreeSet::new();
        let mut seen_plugins = BTreeSet::new();
        for (key, pkg) in &self.packages {
            ensure(
                pkg.source.identity().as_str() == key.as_str(),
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
    let mut desired_by_id: BTreeMap<PackageKey, PackageSource> = BTreeMap::new();
    for src in desired {
        desired_by_id
            .entry(PackageKey::new(src.identity()))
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
            to_remove.push(id.as_str().to_owned());
        }
    }

    SyncPlan {
        to_install,
        to_update,
        to_remove,
    }
}
