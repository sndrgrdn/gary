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
    write_tmp_atomic(path, |file| file.write_all(bytes))
}

/// Atomically streams `value` as JSON to `path` via a PID- and sequence-unique sibling temp file,
/// `flush()`, `sync_all()`, and `rename()`, cleaning up the temp file on any error.
pub fn write_json_atomic<T: serde::Serialize + ?Sized>(path: &Path, value: &T) -> io::Result<()> {
    write_tmp_atomic(path, |file| {
        serde_json::to_writer(&mut *file, value).map_err(io::Error::other)
    })
}

fn write_tmp_atomic(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> io::Result<()> {
    let target = resolve_symlink_target(path);
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    if !parent.as_os_str().is_empty() {
        fs::create_dir_all(parent)?;
    }

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("gary-atomic");
    let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)?;
    let write_res = write(&mut file)
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all());
    if let Err(err) = write_res {
        drop(file);
        drop(fs::remove_file(&tmp_path));
        return Err(err);
    }
    drop(file);
    if let Err(err) = fs::rename(&tmp_path, &target) {
        drop(fs::remove_file(&tmp_path));
        return Err(err);
    }
    Ok(())
}
