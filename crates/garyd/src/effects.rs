//! Dedicated daemon effects worker (`SyncState` retry tracking + `keys.toml` mtime/inode watcher).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime};

use gary_config::Theme;
use gary_types::{Hotkey, HyperKeySpec};
use garyd_core::KeysConfig;

use crate::server::DaemonEffectsSink;

const RETRY_BASE_DELAY: Duration = Duration::from_millis(500);
const MAX_RETRY_BACKOFF: Duration = Duration::from_secs(10);

#[expect(
    clippy::disallowed_methods,
    reason = "effects worker computes real monotonic backoff deadlines only on failed syncs"
)]
fn monotonic_now() -> Instant {
    Instant::now()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SyncState<T> {
    InSync,
    Failed {
        desired: T,
        attempts: u32,
        next_retry_at: Instant,
    },
}

impl<T: Clone> SyncState<T> {
    fn apply(
        &mut self,
        label: &str,
        desired: T,
        now: Instant,
        op: impl FnOnce(&T) -> Result<(), String>,
    ) {
        let prev_attempts = match self {
            Self::Failed { attempts, .. } => *attempts,
            Self::InSync => 0,
        };
        match op(&desired) {
            Ok(()) => {
                *self = Self::InSync;
            }
            Err(err) => {
                let attempts = prev_attempts.saturating_add(1);
                let factor = 1u32.checked_shl(prev_attempts.min(5)).unwrap_or(u32::MAX);
                let delay = RETRY_BASE_DELAY
                    .saturating_mul(factor)
                    .min(MAX_RETRY_BACKOFF);
                eprintln!("garyd: {label} failed (attempt {attempts}): {err}");
                *self = Self::Failed {
                    desired,
                    attempts,
                    next_retry_at: now + delay,
                };
            }
        }
    }

    fn next_retry_at(&self) -> Option<Instant> {
        match self {
            Self::Failed { next_retry_at, .. } => Some(*next_retry_at),
            Self::InSync => None,
        }
    }

    fn retry_if_due(
        &mut self,
        label: &str,
        now: Instant,
        op: impl FnOnce(&T) -> Result<(), String>,
    ) {
        let due_desired = match self {
            Self::Failed {
                desired,
                next_retry_at,
                ..
            } if now >= *next_retry_at => Some(desired.clone()),
            Self::InSync | Self::Failed { .. } => None,
        };
        if let Some(desired) = due_desired {
            self.apply(label, desired, now, op);
        }
    }
}

pub(crate) enum EffectCommand {
    SyncHyperKey(Option<HyperKeySpec>),
    SyncHotkeys(BTreeSet<Hotkey>),
    ActivateApp(String),
    PersistTheme(Theme),
    RefreshAfterWake,
    Shutdown,
}

pub(crate) fn run_effects_worker(
    sink: Arc<dyn DaemonEffectsSink>,
    rx: mpsc::Receiver<EffectCommand>,
) {
    let mut hyper_sync: SyncState<Option<HyperKeySpec>> = SyncState::InSync;
    let mut hotkeys_sync: SyncState<BTreeSet<Hotkey>> = SyncState::InSync;
    let mut refresh_sync: SyncState<()> = SyncState::InSync;

    loop {
        let next_retry = [
            hyper_sync.next_retry_at(),
            hotkeys_sync.next_retry_at(),
            refresh_sync.next_retry_at(),
        ]
        .into_iter()
        .flatten()
        .min();
        let cmd = match next_retry {
            None => match rx.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => break,
            },
            Some(deadline) => {
                let remaining = deadline.saturating_duration_since(monotonic_now());
                match rx.recv_timeout(remaining) {
                    Ok(cmd) => Some(cmd),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        };
        let now = monotonic_now();
        match cmd {
            Some(EffectCommand::SyncHyperKey(spec)) => {
                hyper_sync.apply("set_hyperkey", spec, now, |s| sink.sync_hyperkey(*s));
            }
            Some(EffectCommand::SyncHotkeys(hotkeys)) => {
                hotkeys_sync.apply("set_global_hotkeys", hotkeys, now, |h| sink.sync_hotkeys(h));
            }
            Some(EffectCommand::ActivateApp(target)) => sink.activate_app(&target),
            Some(EffectCommand::PersistTheme(theme)) => sink.persist_theme(&theme),
            Some(EffectCommand::RefreshAfterWake) => {
                refresh_sync.apply("refresh_after_wake", (), now, |()| sink.refresh_input());
            }
            Some(EffectCommand::Shutdown) => {
                if let Err(err) = sink.sync_hyperkey(None) {
                    eprintln!("garyd: shutdown set_hyperkey(None) failed: {err}");
                }
                if let Err(err) = sink.sync_hotkeys(&BTreeSet::new()) {
                    eprintln!("garyd: shutdown set_global_hotkeys(empty) failed: {err}");
                }
                break;
            }
            None => {
                hyper_sync.retry_if_due("set_hyperkey", now, |s| sink.sync_hyperkey(*s));
                hotkeys_sync.retry_if_due("set_global_hotkeys", now, |h| sink.sync_hotkeys(h));
                refresh_sync.retry_if_due("refresh_after_wake", now, |()| sink.refresh_input());
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: SystemTime,
    inode: u64,
}

fn read_file_stamp(path: &Path) -> Option<FileStamp> {
    use std::os::unix::fs::MetadataExt;

    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    Some(FileStamp {
        modified,
        inode: meta.ino(),
    })
}

pub(crate) struct KeysWatcher {
    path: PathBuf,
    last_stamp: Option<FileStamp>,
}

impl KeysWatcher {
    pub(crate) fn new(path: PathBuf) -> Self {
        let last_stamp = read_file_stamp(&path);
        Self { path, last_stamp }
    }

    pub(crate) fn poll_update(&mut self) -> Option<KeysConfig> {
        let current = read_file_stamp(&self.path);
        if current == self.last_stamp {
            return None;
        }
        self.last_stamp = current;
        if current.is_none() {
            return Some(KeysConfig::default());
        }
        let raw = match std::fs::read_to_string(&self.path) {
            Ok(raw) => raw,
            Err(err) => {
                eprintln!(
                    "garyd: failed to read {} ({err}); keeping last-known-good",
                    self.path.display()
                );
                return None;
            }
        };
        match KeysConfig::parse_toml(&raw) {
            Ok(cfg) => Some(cfg),
            Err(err) => {
                eprintln!(
                    "garyd: failed to parse {} ({err}); keeping last-known-good",
                    self.path.display()
                );
                None
            }
        }
    }
}
