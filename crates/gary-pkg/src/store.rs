//! Atomic filesystem package staging, symlink-safe copying, validated registry persistence, and rollback.

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::{PackageIdentity, PackageSource};
use gary_types::{InvariantViolation, PluginOrigin};

use crate::discovery::{DiscoveryError, discover_plugins};
use crate::plan::{InstalledPackage, InstalledRegistry, is_safe_store_dir_name};

static NEXT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Error during package store operations.
#[derive(Debug)]
pub enum StoreError {
    Io(std::io::Error),
    Json(serde_json::Error),
    CorruptRegistry(InvariantViolation),
    Discovery(DiscoveryError),
    SymlinkNotAllowed(PathBuf),
    NoPluginsFound(PathBuf),
    MissingEntryPoint {
        plugin: String,
        path: PathBuf,
    },
    DuplicatePluginId {
        plugin: String,
        existing_package: String,
    },
    UnsupportedWithoutTool(PackageSource),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "package store I/O error: {e}"),
            Self::Json(e) => write!(f, "package registry JSON error: {e}"),
            Self::CorruptRegistry(v) => write!(f, "corrupt package registry: {v}"),
            Self::Discovery(e) => e.fmt(f),
            Self::SymlinkNotAllowed(p) => {
                write!(
                    f,
                    "symlinks are not permitted in plugin packages: {}",
                    p.display()
                )
            }
            Self::NoPluginsFound(p) => {
                write!(f, "no valid manifest.json found under {}", p.display())
            }
            Self::MissingEntryPoint { plugin, path } => write!(
                f,
                "plugin {plugin} references missing entry point {}",
                path.display()
            ),
            Self::DuplicatePluginId {
                plugin,
                existing_package,
            } => write!(
                f,
                "plugin {plugin} is already provided by installed package {existing_package}"
            ),
            Self::UnsupportedWithoutTool(src) => write!(
                f,
                "remote source {src} requires an external fetcher (git/npm)"
            ),
        }
    }
}

impl Error for StoreError {}

/// Hermetic managed package store rooted at an explicit directory.
#[derive(Debug, Clone)]
pub struct PackageStore {
    root: PathBuf,
}

impl PackageStore {
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    #[must_use]
    pub fn registry_path(&self) -> PathBuf {
        self.root.join("registry.json")
    }

    /// Loads and validates `registry.json`, rejecting invariant-violating or unsafe store entries.
    pub fn load_registry(&self) -> Result<InstalledRegistry, StoreError> {
        let path = self.registry_path();
        if !path.exists() {
            return Ok(InstalledRegistry::new());
        }
        let raw = fs::read_to_string(path).map_err(StoreError::Io)?;
        let reg: InstalledRegistry = serde_json::from_str(&raw).map_err(StoreError::Json)?;
        reg.check_invariants()
            .map_err(StoreError::CorruptRegistry)?;
        Ok(reg)
    }

    /// Persists `registry.json` atomically via unique sibling temp file + rename.
    pub fn save_registry(&self, registry: &InstalledRegistry) -> Result<(), StoreError> {
        registry
            .check_invariants()
            .map_err(StoreError::CorruptRegistry)?;
        fs::create_dir_all(&self.root).map_err(StoreError::Io)?;
        let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .root
            .join(format!(".registry.{}-{seq}.tmp", std::process::id()));
        let bytes = serde_json::to_vec_pretty(registry).map_err(StoreError::Json)?;
        fs::write(&tmp, bytes).map_err(StoreError::Io)?;
        if let Err(e) = fs::rename(&tmp, self.registry_path()) {
            drop(fs::remove_file(&tmp));
            return Err(StoreError::Io(e));
        }
        Ok(())
    }

    /// Installs a local `path:` package via symlink-safe staging, validation, and atomic swap with rollback.
    pub fn install_local_path(
        &self,
        source: &PackageSource,
        registry: &mut InstalledRegistry,
    ) -> Result<InstalledPackage, StoreError> {
        let PackageSource::Path(src_dir) = source else {
            return Err(StoreError::UnsupportedWithoutTool(source.clone()));
        };
        let src_path = Path::new(src_dir);
        fs::create_dir_all(&self.root).map_err(StoreError::Io)?;

        let id = source.identity();
        let dir_name = stable_dir_name(&id);
        let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let staging_dir = self.root.join(format!(".staging-{dir_name}-{seq}"));
        let backup_dir = self.root.join(format!(".backup-{dir_name}-{seq}"));
        let final_dir = self.root.join(&dir_name);

        if let Err(err) = copy_dir_no_symlinks(src_path, &staging_dir) {
            drop(fs::remove_dir_all(&staging_dir));
            return Err(err);
        }

        let discovered = discover_plugins(&staging_dir, PluginOrigin::User).map_err(|e| {
            drop(fs::remove_dir_all(&staging_dir));
            StoreError::Discovery(e)
        })?;
        if discovered.is_empty() {
            drop(fs::remove_dir_all(&staging_dir));
            return Err(StoreError::NoPluginsFound(src_path.to_path_buf()));
        }
        let mut plugin_ids = BTreeSet::new();
        for dp in &discovered {
            for entry in dp.manifest.entry_points.values() {
                let ep = dp.root.join(entry);
                let ok = fs::symlink_metadata(&ep)
                    .is_ok_and(|m| !m.file_type().is_symlink() && m.is_file());
                if !ok {
                    drop(fs::remove_dir_all(&staging_dir));
                    return Err(StoreError::MissingEntryPoint {
                        plugin: dp.manifest.id.to_string(),
                        path: ep,
                    });
                }
            }
            plugin_ids.insert(dp.manifest.id.clone());
        }

        for (existing_id, existing_pkg) in &registry.packages {
            if existing_id == id.as_str() {
                continue;
            }
            if let Some(dup) = plugin_ids
                .iter()
                .find(|p| existing_pkg.plugins.contains(*p))
            {
                drop(fs::remove_dir_all(&staging_dir));
                return Err(StoreError::DuplicatePluginId {
                    plugin: dup.to_string(),
                    existing_package: existing_id.clone(),
                });
            }
        }

        let record = InstalledPackage {
            source: source.clone(),
            store_dir_name: dir_name,
            plugins: plugin_ids,
        };
        let mut next_registry = registry.clone();
        next_registry.insert(&id, record.clone());
        next_registry.check_invariants().map_err(|v| {
            drop(fs::remove_dir_all(&staging_dir));
            StoreError::CorruptRegistry(v)
        })?;

        let had_existing = final_dir.exists();
        if had_existing {
            fs::rename(&final_dir, &backup_dir).map_err(|e| {
                drop(fs::remove_dir_all(&staging_dir));
                StoreError::Io(e)
            })?;
        }
        if let Err(e) = fs::rename(&staging_dir, &final_dir) {
            drop(fs::remove_dir_all(&staging_dir));
            if had_existing {
                drop(fs::rename(&backup_dir, &final_dir));
            }
            return Err(StoreError::Io(e));
        }
        if let Err(e) = self.save_registry(&next_registry) {
            drop(fs::remove_dir_all(&final_dir));
            if had_existing {
                drop(fs::rename(&backup_dir, &final_dir));
            }
            return Err(e);
        }
        if had_existing {
            drop(fs::remove_dir_all(&backup_dir));
        }
        *registry = next_registry;
        Ok(record)
    }

    /// Removes an installed package safely after validating its directory name and persisting the registry.
    pub fn remove_by_identity(
        &self,
        identity: &str,
        registry: &mut InstalledRegistry,
    ) -> Result<bool, StoreError> {
        registry
            .check_invariants()
            .map_err(StoreError::CorruptRegistry)?;
        let Some(target) = registry.packages.get(identity) else {
            return Ok(false);
        };
        if !is_safe_store_dir_name(&target.store_dir_name) {
            return Err(StoreError::CorruptRegistry(
                gary_types::InvariantViolation::new(
                    "InstalledRegistry",
                    format!(
                        "refusing to remove unsafe store_dir_name {:?}",
                        target.store_dir_name
                    ),
                ),
            ));
        }
        let dir_name = target.store_dir_name.clone();
        let mut next_registry = registry.clone();
        next_registry.packages.remove(identity);
        self.save_registry(&next_registry)?;

        let dir = self.root.join(&dir_name);
        if dir.exists() {
            fs::remove_dir_all(&dir).map_err(StoreError::Io)?;
        }
        *registry = next_registry;
        Ok(true)
    }
}

/// Deterministic FNV-1a 64-bit hex slug for a package identity (safe filename, no external crate).
#[must_use]
pub fn stable_dir_name(id: &PackageIdentity) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in id.as_str().as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("pkg-{hash:016x}")
}

fn copy_dir_no_symlinks(src: &Path, dst: &Path) -> Result<(), StoreError> {
    let root_meta = fs::symlink_metadata(src).map_err(StoreError::Io)?;
    if root_meta.file_type().is_symlink() {
        return Err(StoreError::SymlinkNotAllowed(src.to_path_buf()));
    }
    fs::create_dir_all(dst).map_err(StoreError::Io)?;
    let mut entries: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(src).map_err(StoreError::Io)? {
        entries.push(entry.map_err(StoreError::Io)?.path());
    }
    entries.sort();
    for path in entries {
        let Some(name) = path.file_name() else {
            continue;
        };
        let meta = fs::symlink_metadata(&path).map_err(StoreError::Io)?;
        if meta.file_type().is_symlink() {
            return Err(StoreError::SymlinkNotAllowed(path));
        }
        let target = dst.join(name);
        if meta.is_dir() {
            copy_dir_no_symlinks(&path, &target)?;
        } else if meta.is_file() {
            fs::copy(&path, &target).map_err(StoreError::Io)?;
        }
    }
    Ok(())
}
