//! Crash-safe system restoration marker (`system-restore.json`) for `gary restore-after`.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Persisted snapshot of macOS desktop state claimed by Gary (menu bar hidden / Dock auto-hide).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestoreState {
    pub pid: i32,
    pub menubar_hidden: bool,
    pub dock_autohide_prior: Option<bool>,
}

/// Atomic file handle for reading, writing, and clearing `system-restore.json`.
#[derive(Debug, Clone)]
pub struct SystemRestoreFile;

impl SystemRestoreFile {
    /// Reads the restore marker if present.
    pub fn read(path: &Path) -> std::io::Result<Option<RestoreState>> {
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(path)?;
        let state = serde_json::from_str(&raw)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        Ok(Some(state))
    }

    /// Writes the restore marker atomically via sibling temp file + rename.
    pub fn write(path: &Path, state: &RestoreState) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("tmp");
        let bytes = serde_json::to_vec_pretty(state)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        fs::write(&tmp, bytes)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Removes the restore marker if present.
    pub fn clear(path: &Path) -> std::io::Result<()> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}
