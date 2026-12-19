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

/// File name of the advisory lock guarding all store transactions.
pub const STORE_LOCK_FILE: &str = ".store.lock";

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
    RollbackFailed {
        original: Box<StoreError>,
        action: &'static str,
        path: PathBuf,
        rollback: std::io::Error,
    },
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
            Self::RollbackFailed {
                original,
                action,
                path,
                rollback,
            } => write!(
                f,
                "{original}; rollback failed while {action} at {}: {rollback}",
                path.display()
            ),
        }
    }
}

impl Error for StoreError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Json(e) => Some(e),
            Self::Discovery(e) => Some(e),
            Self::RollbackFailed { original, .. } => Some(original.as_ref()),
            Self::CorruptRegistry(_)
            | Self::SymlinkNotAllowed(_)
            | Self::NoPluginsFound(_)
            | Self::MissingEntryPoint { .. }
            | Self::DuplicatePluginId { .. }
            | Self::UnsupportedWithoutTool(_) => None,
        }
    }
}

/// RAII guard holding the exclusive advisory store lock until dropped.
struct StoreLock {
    file: fs::File,
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        drop(self.file.unlock());
    }
}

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

    /// Acquires the exclusive cross-process advisory lock for `self.root`.
    fn acquire_lock(&self) -> Result<StoreLock, StoreError> {
        fs::create_dir_all(&self.root).map_err(StoreError::Io)?;
        let path = self.root.join(STORE_LOCK_FILE);
        let file = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .map_err(StoreError::Io)?;
        file.lock().map_err(StoreError::Io)?;
        Ok(StoreLock { file })
    }

    /// Cleans crash artifacts (staging, trash, temp registry files) and recovers orphaned backups.
    pub fn reconcile(&self) -> Result<(), StoreError> {
        let _guard = self.acquire_lock()?;
        self.reconcile_locked()
    }

    /// Loads and validates `registry.json`, rejecting invariant-violating or unsafe store entries.
    pub fn load_registry(&self) -> Result<InstalledRegistry, StoreError> {
        let _guard = self.acquire_lock()?;
        self.reconcile_locked()?;
        self.load_registry_locked()
    }

    /// Persists `registry.json` atomically via unique sibling temp file + rename.
    pub fn save_registry(&self, registry: &InstalledRegistry) -> Result<(), StoreError> {
        let _guard = self.acquire_lock()?;
        self.reconcile_locked()?;
        self.save_registry_locked(registry)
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
        let _guard = self.acquire_lock()?;
        self.reconcile_locked()?;

        let id = source.identity();
        let dir_name = stable_dir_name(&id);
        let staging_dir = self.unique_side_path("staging", &dir_name);
        let backup_dir = self.unique_side_path("backup", &dir_name);
        let final_dir = self.root.join(&dir_name);

        if let Err(err) = copy_dir_no_symlinks(src_path, &staging_dir) {
            cleanup_path_quiet(&staging_dir);
            return Err(err);
        }

        let discovered = discover_plugins(&staging_dir, PluginOrigin::User).map_err(|e| {
            cleanup_path_quiet(&staging_dir);
            StoreError::Discovery(e)
        })?;
        if discovered.is_empty() {
            cleanup_path_quiet(&staging_dir);
            return Err(StoreError::NoPluginsFound(src_path.to_path_buf()));
        }
        let mut plugin_ids = BTreeSet::new();
        for dp in &discovered {
            for entry in dp.manifest.entry_points.values() {
                let ep = dp.root.join(entry);
                let ok = fs::symlink_metadata(&ep)
                    .is_ok_and(|m| !m.file_type().is_symlink() && m.is_file());
                if !ok {
                    cleanup_path_quiet(&staging_dir);
                    return Err(StoreError::MissingEntryPoint {
                        plugin: dp.manifest.id.to_string(),
                        path: ep,
                    });
                }
            }
            plugin_ids.insert(dp.manifest.id.clone());
        }

        let base_registry = if self.registry_path().exists() {
            self.load_registry_locked()?
        } else {
            registry.clone()
        };
        for (existing_id, existing_pkg) in &base_registry.packages {
            if existing_id.as_str() == id.as_str() {
                continue;
            }
            if let Some(dup) = plugin_ids
                .iter()
                .find(|p| existing_pkg.plugins.contains(*p))
            {
                cleanup_path_quiet(&staging_dir);
                return Err(StoreError::DuplicatePluginId {
                    plugin: dup.to_string(),
                    existing_package: existing_id.as_str().to_owned(),
                });
            }
        }

        let record = InstalledPackage {
            source: source.clone(),
            store_dir_name: dir_name.clone(),
            plugins: plugin_ids,
        };
        let mut next_registry = base_registry;
        next_registry.insert(&id, record.clone());
        next_registry.check_invariants().map_err(|v| {
            cleanup_path_quiet(&staging_dir);
            StoreError::CorruptRegistry(v)
        })?;

        let had_existing = path_exists(&final_dir);
        if had_existing {
            fs::rename(&final_dir, &backup_dir).map_err(|e| {
                cleanup_path_quiet(&staging_dir);
                StoreError::Io(e)
            })?;
        }
        if let Err(e) = fs::rename(&staging_dir, &final_dir) {
            cleanup_path_quiet(&staging_dir);
            if had_existing {
                return Err(rollback_or_error(
                    &backup_dir,
                    &final_dir,
                    StoreError::Io(e),
                    "restore previous package after staging swap failure",
                ));
            }
            return Err(StoreError::Io(e));
        }
        if let Err(e) = self.save_registry_locked(&next_registry) {
            let trash_dir = self.unique_side_path("trash", &dir_name);
            if let Err(move_err) = fs::rename(&final_dir, &trash_dir) {
                return Err(StoreError::RollbackFailed {
                    original: Box::new(e),
                    action: "move new package aside after registry save failure",
                    path: final_dir,
                    rollback: move_err,
                });
            }
            if had_existing {
                let error = rollback_or_error(
                    &backup_dir,
                    &final_dir,
                    e,
                    "restore previous package after registry save failure",
                );
                cleanup_path_quiet(&trash_dir);
                return Err(error);
            }
            cleanup_path_quiet(&trash_dir);
            return Err(e);
        }
        if had_existing {
            cleanup_path_quiet(&backup_dir);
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
        let _guard = self.acquire_lock()?;
        self.reconcile_locked()?;
        registry
            .check_invariants()
            .map_err(StoreError::CorruptRegistry)?;
        let current = if self.registry_path().exists() {
            self.load_registry_locked()?
        } else {
            registry.clone()
        };
        let Some(target) = current.packages.get(identity) else {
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
        let mut next_registry = current.clone();
        next_registry.packages.remove(identity);
        let dir = self.root.join(&dir_name);
        let trash_dir = self.unique_side_path("trash", &dir_name);
        let mut moved = false;
        if path_exists(&dir) {
            fs::rename(&dir, &trash_dir).map_err(StoreError::Io)?;
            moved = true;
        }
        if let Err(e) = self.save_registry_locked(&next_registry) {
            if moved {
                return Err(rollback_or_error(
                    &trash_dir,
                    &dir,
                    e,
                    "restore package directory after registry save failure",
                ));
            }
            return Err(e);
        }
        if moved {
            cleanup_path_quiet(&trash_dir);
        }
        *registry = next_registry;
        Ok(true)
    }

    fn unique_side_path(&self, kind: &str, dir_name: &str) -> PathBuf {
        let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        self.root.join(format!(".{kind}-{dir_name}-{pid}-{seq}"))
    }

    fn load_registry_locked(&self) -> Result<InstalledRegistry, StoreError> {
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

    fn save_registry_locked(&self, registry: &InstalledRegistry) -> Result<(), StoreError> {
        registry
            .check_invariants()
            .map_err(StoreError::CorruptRegistry)?;
        fs::create_dir_all(&self.root).map_err(StoreError::Io)?;
        let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .root
            .join(format!(".registry.{}-{seq}.tmp", std::process::id()));
        let bytes = serde_json::to_vec_pretty(registry).map_err(StoreError::Json)?;
        if let Err(e) = fs::write(&tmp, bytes) {
            cleanup_path_quiet(&tmp);
            return Err(StoreError::Io(e));
        }
        if let Err(e) = fs::rename(&tmp, self.registry_path()) {
            cleanup_path_quiet(&tmp);
            return Err(StoreError::Io(e));
        }
        Ok(())
    }

    fn reconcile_locked(&self) -> Result<(), StoreError> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(StoreError::Io(e)),
        };
        let mut items = Vec::new();
        for entry in entries {
            let entry = entry.map_err(StoreError::Io)?;
            let name = entry.file_name().to_string_lossy().into_owned();
            items.push((name, entry.path()));
        }
        items.sort();
        for (name, path) in items {
            if name.starts_with(".staging-")
                || name.starts_with(".trash-")
                || (name.starts_with(".registry.") && name.ends_with(".tmp"))
            {
                remove_path(&path).map_err(StoreError::Io)?;
            } else if let Some(dir_name) = backup_target_dir_name(&name) {
                let target = self.root.join(dir_name);
                if path_exists(&target) {
                    remove_path(&path).map_err(StoreError::Io)?;
                } else {
                    fs::rename(&path, &target).map_err(StoreError::Io)?;
                }
            }
        }
        Ok(())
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

fn backup_target_dir_name(name: &str) -> Option<&str> {
    let rest = name.strip_prefix(".backup-")?;
    let (head, seq) = rest.rsplit_once('-')?;
    if seq.is_empty() || !seq.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (dir_name, pid) = head.rsplit_once('-')?;
    if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    is_safe_store_dir_name(dir_name).then_some(dir_name)
}

fn rollback_or_error(
    from: &Path,
    to: &Path,
    original: StoreError,
    action: &'static str,
) -> StoreError {
    match fs::rename(from, to) {
        Ok(()) => original,
        Err(rollback) => StoreError::RollbackFailed {
            original: Box::new(original),
            action,
            path: from.to_path_buf(),
            rollback,
        },
    }
}

fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn remove_path(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn cleanup_path_quiet(path: &Path) {
    drop(remove_path(path));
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
