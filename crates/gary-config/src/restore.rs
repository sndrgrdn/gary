//! Crash-safe system restoration marker (`system-restore.json`) for `gary restore-after`.

use std::fs;
use std::path::Path;

use gary_types::RestoreState;

use crate::atomic::write_atomic;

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

    /// Writes the restore marker atomically via PID-unique sibling temp file + `sync_all` + rename.
    pub fn write(path: &Path, state: &RestoreState) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(state)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        write_atomic(path, &bytes)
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
