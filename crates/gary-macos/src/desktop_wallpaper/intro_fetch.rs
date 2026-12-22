#![forbid(unsafe_code)]

//! Safe lazy on-demand intro `.mp4` resolver and bounded disk cache (pristine repos untouched).

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::{Duration, SystemTime};

use super::intro_state::intro_lookup_parts;

const INTRO_CACHE_CAP: usize = 8;
const MAX_INTRO_BYTES: u64 = 64 * 1024 * 1024;
const MISSING_CACHE_CAP: usize = 256;
const LS_TREE_TIMEOUT: Duration = Duration::from_secs(3);
const GIT_SHOW_TIMEOUT: Duration = Duration::from_secs(10);

static NEXT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);
static MISSING_INTROS: Mutex<Option<BTreeSet<(PathBuf, String)>>> = Mutex::new(None);

#[expect(
    clippy::disallowed_methods,
    reason = "resolves user cache directory once at OS boundary"
)]
fn intro_cache_root() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|v| !v.is_empty())?;
    Some(PathBuf::from(home).join("Library/Caches/gary/theme-intros"))
}

#[expect(
    clippy::disallowed_methods,
    reason = "updates LRU mtime on live cache hit"
)]
fn touch_file(path: &Path) {
    if let Ok(file) = fs::File::open(path) {
        drop(file.set_modified(SystemTime::now()));
    }
}

fn is_confirmed_missing(theme_dir: &Path, stem: &str) -> bool {
    let guard = MISSING_INTROS.lock();
    guard.ok().is_some_and(|slot| {
        slot.as_ref()
            .is_some_and(|set| set.contains(&(theme_dir.to_path_buf(), stem.to_owned())))
    })
}

fn record_confirmed_missing(theme_dir: &Path, stem: &str) {
    let guard = MISSING_INTROS.lock();
    if let Ok(mut slot) = guard {
        let set = slot.get_or_insert_with(BTreeSet::new);
        if set.len() >= MISSING_CACHE_CAP {
            set.clear();
        }
        set.insert((theme_dir.to_path_buf(), stem.to_owned()));
    }
}

fn open_unique_temp(path: &Path) -> Result<(PathBuf, fs::File), std::io::Error> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("intro.mp4");
    let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!("{name}.gary.{}.{seq}.tmp", std::process::id()));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&tmp)?;
    Ok((tmp, file))
}

#[cfg(test)]
fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), std::io::Error> {
    use std::io::Write;
    let (tmp, mut file) = open_unique_temp(path)?;
    let res = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = res {
        drop(fs::remove_file(&tmp));
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, path) {
        drop(fs::remove_file(&tmp));
        return Err(err);
    }
    Ok(())
}

fn collect_mp4_files(dir: &Path, out: &mut Vec<(SystemTime, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_dir() {
            collect_mp4_files(&path, out);
        } else if ft.is_file() && path.extension().and_then(|s| s.to_str()) == Some("mp4") {
            let mtime = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            out.push((mtime, path));
        }
    }
}

fn evict_intro_cache(cache_root: &Path, cap: usize) {
    let mut files = Vec::new();
    collect_mp4_files(cache_root, &mut files);
    if files.len() <= cap {
        return;
    }
    files.sort_by_key(|(t, p)| (*t, p.clone()));
    let remove_count = files.len() - cap;
    for (_, path) in files.into_iter().take(remove_count) {
        drop(fs::remove_file(&path));
        if let Some(parent) = path.parent()
            && parent != cache_root
        {
            drop(fs::remove_dir(parent));
        }
    }
}

fn kill_and_reap(child: &mut Child) {
    drop(child.kill());
    drop(child.wait());
}

enum LsTreeOutcome {
    Present,
    ConfirmedMissing,
    TransientError,
}

fn check_intro_in_git_head(theme_dir: &Path, rel_path: &str) -> LsTreeOutcome {
    let Ok(mut child) = Command::new("/usr/bin/git")
        .arg("-C")
        .arg(theme_dir)
        .args(["ls-tree", "HEAD", "--", rel_path])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return LsTreeOutcome::TransientError;
    };
    let Some(mut stdout) = child.stdout.take() else {
        kill_and_reap(&mut child);
        return LsTreeOutcome::TransientError;
    };
    let (tx, rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let res = stdout.by_ref().take(4096).read_to_end(&mut buf);
        drop(tx.send(res.map(|_| buf)));
    });
    let read_res = rx.recv_timeout(LS_TREE_TIMEOUT);
    let Ok(Ok(buf)) = read_res else {
        kill_and_reap(&mut child);
        drop(reader.join());
        return LsTreeOutcome::TransientError;
    };
    let Ok(status) = child.wait() else {
        drop(reader.join());
        return LsTreeOutcome::TransientError;
    };
    drop(reader.join());
    if !status.success() {
        return LsTreeOutcome::TransientError;
    }
    if buf.is_empty() {
        LsTreeOutcome::ConfirmedMissing
    } else {
        LsTreeOutcome::Present
    }
}

fn stream_git_show_to_cache(theme_dir: &Path, rel_path: &str, dest: &Path) -> bool {
    let Ok((tmp, mut file)) = open_unique_temp(dest) else {
        return false;
    };
    let obj = format!("HEAD:{rel_path}");
    let Ok(mut child) = Command::new("/usr/bin/git")
        .arg("-C")
        .arg(theme_dir)
        .args(["show", &obj])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        drop(file);
        drop(fs::remove_file(&tmp));
        return false;
    };
    let Some(stdout) = child.stdout.take() else {
        kill_and_reap(&mut child);
        drop(file);
        drop(fs::remove_file(&tmp));
        return false;
    };
    let (tx, rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        let mut limited = stdout.take(MAX_INTRO_BYTES + 1);
        let copied = std::io::copy(&mut limited, &mut file);
        let synced = if copied.is_ok() {
            file.sync_all()
        } else {
            Ok(())
        };
        drop(file);
        drop(tx.send(copied.and_then(|n| synced.map(|()| n))));
    });
    let streamed = rx.recv_timeout(GIT_SHOW_TIMEOUT);
    let Ok(Ok(bytes_written)) = streamed else {
        kill_and_reap(&mut child);
        drop(reader.join());
        drop(fs::remove_file(&tmp));
        return false;
    };
    let Ok(status) = child.wait() else {
        drop(reader.join());
        drop(fs::remove_file(&tmp));
        return false;
    };
    drop(reader.join());
    if !status.success() || bytes_written == 0 || bytes_written > MAX_INTRO_BYTES {
        drop(fs::remove_file(&tmp));
        return false;
    }
    if fs::rename(&tmp, dest).is_err() {
        drop(fs::remove_file(&tmp));
        return false;
    }
    true
}

/// Resolves an intro `.mp4` locally, from cache, or lazily via `git show HEAD:...` without
/// modifying any pristine repository's working tree or `.git/info/sparse-checkout`.
pub(crate) fn resolve_or_fetch_intro(wallpaper_path: &str) -> Option<PathBuf> {
    let (theme_dir, theme_id, stem) = intro_lookup_parts(wallpaper_path)?;
    let local = theme_dir
        .join("backgrounds/intros")
        .join(format!("{stem}.mp4"));
    if local.is_file() {
        return Some(local);
    }
    let cache_root = intro_cache_root()?;
    let cached = cache_root.join(&theme_id).join(format!("{stem}.mp4"));
    if let Ok(meta) = fs::metadata(&cached)
        && meta.is_file()
        && meta.len() > 0
    {
        touch_file(&cached);
        return Some(cached);
    }
    if !theme_dir.join(".git").exists() || is_confirmed_missing(&theme_dir, &stem) {
        return None;
    }
    let rel_path = format!("backgrounds/intros/{stem}.mp4");
    match check_intro_in_git_head(&theme_dir, &rel_path) {
        LsTreeOutcome::ConfirmedMissing => {
            record_confirmed_missing(&theme_dir, &stem);
            return None;
        }
        LsTreeOutcome::TransientError => return None,
        LsTreeOutcome::Present => {}
    }
    if !stream_git_show_to_cache(&theme_dir, &rel_path, &cached) {
        return None;
    }
    evict_intro_cache(&cache_root, INTRO_CACHE_CAP);
    Some(cached)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

    #[tear_pbt::test]
    fn evict_intro_cache_retains_newest_entries_and_prunes_empty_dirs() {
        property(gens::u8_range(9..=14), |_cx, total| {
            let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("gary-intro-evict-{}-{id}", std::process::id()));
            prop_assert!(fs::create_dir_all(&root).is_ok());
            for i in 0..u64::from(total) {
                let p = root.join(format!("t{i}")).join(format!("clip-{i}.mp4"));
                let ok = write_bytes_atomic(&p, b"mp4").is_ok();
                prop_assert!(ok);
                if let Ok(f) = fs::File::open(&p) {
                    drop(f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(100 + i)));
                }
            }
            evict_intro_cache(&root, INTRO_CACHE_CAP);
            let mut remaining = Vec::new();
            collect_mp4_files(&root, &mut remaining);
            let min_kept = u64::from(total) - INTRO_CACHE_CAP as u64;
            for i in 0..min_kept {
                prop_assert!(!root.join(format!("t{i}")).exists());
            }
            drop(fs::remove_dir_all(&root));
            prop_assert_eq!(remaining.len(), INTRO_CACHE_CAP);
            for (_, p) in remaining {
                let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let idx: u64 = name
                    .strip_prefix("clip-")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                prop_assert!(idx >= min_kept);
            }
        })
        .check();
    }
}
