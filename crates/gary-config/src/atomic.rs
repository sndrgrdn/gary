//! Shared symlink-aware atomic file persistence helpers.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_SYMLINK_HOPS: usize = 16;

static NEXT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Resolves symlinks (including dangling symlinks whose target does not exist yet) so atomic
/// rename updates the symlink target file instead of replacing the symlink itself.
#[must_use]
pub fn resolve_symlink_target(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    for _ in 0..MAX_SYMLINK_HOPS {
        let Ok(meta) = fs::symlink_metadata(&current) else {
            break;
        };
        if !meta.file_type().is_symlink() {
            return fs::canonicalize(&current).unwrap_or(current);
        }
        let Ok(target) = fs::read_link(&current) else {
            break;
        };
        current = if target.is_absolute() {
            target
        } else {
            current
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(target)
        };
    }
    if let Ok(canon) = fs::canonicalize(&current) {
        return canon;
    }
    if let (Some(parent), Some(name)) = (current.parent(), current.file_name())
        && let Ok(canon_parent) = fs::canonicalize(parent)
    {
        return canon_parent.join(name);
    }
    current
}

/// Atomically writes `bytes` to `path` via a PID- and sequence-unique sibling temp file,
/// `sync_all()`, and `rename()`, cleaning up the temp file on any error.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    if !parent.as_os_str().is_empty() {
        fs::create_dir_all(parent)?;
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("gary-atomic");
    let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        drop(fs::remove_file(&tmp_path));
        return Err(err);
    }
    drop(file);
    if let Err(err) = fs::rename(&tmp_path, path) {
        drop(fs::remove_file(&tmp_path));
        return Err(err);
    }
    Ok(())
}

/// Resolves symlinks on `path` first, then writes `bytes` atomically to the resolved target so
/// dotfiles symlinks stay intact.
pub fn write_atomic_resolving_symlink(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let target = resolve_symlink_target(path);
    write_atomic(&target, bytes)
}
