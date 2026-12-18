//! Crash-safe system restoration marker (`system-restore.json`) for `gary restore-after`.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_types::RestoreState;

static NEXT_TMP: AtomicU64 = AtomicU64::new(1);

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
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let seq = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("tmp.{}-{seq}", std::process::id()));
        let bytes = serde_json::to_vec_pretty(state)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        {
            let mut f = File::create(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
        }
        if let Err(e) = fs::rename(&tmp, path) {
            drop(fs::remove_file(&tmp));
            return Err(e);
        }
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
