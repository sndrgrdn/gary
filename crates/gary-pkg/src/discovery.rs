//! Deterministic plugin manifest discovery across package and local plugin directories.

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use gary_config::{ManifestError, PluginManifest};
use gary_types::{PluginId, PluginOrigin};

/// Error while scanning a directory for `manifest.json` files.
#[derive(Debug)]
pub enum DiscoveryError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Manifest {
        path: PathBuf,
        error: ManifestError,
    },
    SymlinkNotAllowed(PathBuf),
    DuplicatePluginId(PluginId),
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "failed to read {}: {source}", path.display()),
            Self::Manifest { path, error } => {
                write!(f, "invalid manifest at {}: {error}", path.display())
            }
            Self::SymlinkNotAllowed(p) => {
                write!(
                    f,
                    "symlinks are not permitted in plugin package: {}",
                    p.display()
                )
            }
            Self::DuplicatePluginId(id) => {
                write!(f, "package defines plugin id {id} more than once")
            }
        }
    }
}

impl Error for DiscoveryError {}

/// A validated plugin manifest paired with its root directory on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveredPlugin {
    pub root: PathBuf,
    pub manifest: PluginManifest,
}

/// Discovers plugins at `dir/manifest.json` or immediate non-symlink child directories
/// `dir/*/manifest.json` in deterministic lexicographical path order.
pub fn discover_plugins(
    dir: &Path,
    origin: PluginOrigin,
) -> Result<Vec<DiscoveredPlugin>, DiscoveryError> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let direct = dir.join("manifest.json");
    if let Ok(meta) = fs::symlink_metadata(&direct) {
        if meta.file_type().is_symlink() {
            return Err(DiscoveryError::SymlinkNotAllowed(direct));
        }
        if meta.is_file() {
            return Ok(vec![load_one(dir, &direct, origin)?]);
        }
    }
    let mut subdirs = Vec::new();
    let entries = fs::read_dir(dir).map_err(|source| DiscoveryError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| DiscoveryError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let meta = fs::symlink_metadata(&path).map_err(|source| DiscoveryError::Io {
            path: path.clone(),
            source,
        })?;
        if meta.file_type().is_symlink() {
            return Err(DiscoveryError::SymlinkNotAllowed(path));
        }
        if meta.is_dir() {
            subdirs.push(path);
        }
    }
    subdirs.sort();

    let mut seen_ids = BTreeSet::new();
    let mut found = Vec::new();
    for sub in subdirs {
        let mf = sub.join("manifest.json");
        if let Ok(meta) = fs::symlink_metadata(&mf) {
            if meta.file_type().is_symlink() {
                return Err(DiscoveryError::SymlinkNotAllowed(mf));
            }
            if meta.is_file() {
                let dp = load_one(&sub, &mf, origin)?;
                if !seen_ids.insert(dp.manifest.id.clone()) {
                    return Err(DiscoveryError::DuplicatePluginId(dp.manifest.id));
                }
                found.push(dp);
            }
        }
    }
    Ok(found)
}

fn load_one(
    root: &Path,
    manifest_path: &Path,
    origin: PluginOrigin,
) -> Result<DiscoveredPlugin, DiscoveryError> {
    let raw = fs::read_to_string(manifest_path).map_err(|source| DiscoveryError::Io {
        path: manifest_path.to_path_buf(),
        source,
    })?;
    let manifest =
        PluginManifest::parse_json(&raw, origin).map_err(|error| DiscoveryError::Manifest {
            path: manifest_path.to_path_buf(),
            error,
        })?;
    Ok(DiscoveredPlugin {
        root: root.to_path_buf(),
        manifest,
    })
}
