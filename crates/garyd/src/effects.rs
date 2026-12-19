//! Dedicated daemon effects worker (`SyncState` retry tracking + `keys.toml` mtime/inode watcher).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::SystemTime;

use gary_config::Theme;
use gary_types::{Hotkey, HyperKeySpec};
use garyd_core::KeysConfig;

use crate::server::DaemonEffectsSink;

const MAX_RETRY_BACKOFF_TICKS: u64 = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
enum SyncState<T> {
    InSync,
    Failed {
        desired: T,
        attempts: u32,
        next_retry_tick: u64,
    },
}

impl<T: Clone> SyncState<T> {
    fn apply(
        &mut self,
        label: &str,
        desired: T,
        tick: u64,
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
                let backoff = (1u64 << prev_attempts.min(4)).min(MAX_RETRY_BACKOFF_TICKS);
                eprintln!("garyd: {label} failed (attempt {attempts}): {err}");
                *self = Self::Failed {
                    desired,
                    attempts,
                    next_retry_tick: tick.saturating_add(backoff),
                };
            }
        }
    }

    fn retry_if_due(&mut self, label: &str, tick: u64, op: impl FnOnce(&T) -> Result<(), String>) {
        let due_desired = match self {
            Self::Failed {
                desired,
                next_retry_tick,
                ..
            } if tick >= *next_retry_tick => Some(desired.clone()),
            Self::InSync | Self::Failed { .. } => None,
        };
        if let Some(desired) = due_desired {
            self.apply(label, desired, tick, op);
        }
    }
}

pub(crate) enum EffectCommand {
    SyncHyperKey(Option<HyperKeySpec>),
    SyncHotkeys(BTreeSet<Hotkey>),
    ActivateApp(String),
    PersistTheme(Theme),
    RefreshAfterWake,
    RetryTick,
    Shutdown,
}

pub(crate) fn run_effects_worker(
    sink: Arc<dyn DaemonEffectsSink>,
    rx: mpsc::Receiver<EffectCommand>,
) {
    let mut hyper_sync: SyncState<Option<HyperKeySpec>> = SyncState::InSync;
    let mut hotkeys_sync: SyncState<BTreeSet<Hotkey>> = SyncState::InSync;
    let mut refresh_sync: SyncState<()> = SyncState::InSync;
    let mut tick: u64 = 0;

    while let Ok(cmd) = rx.recv() {
        match cmd {
            EffectCommand::SyncHyperKey(spec) => {
                hyper_sync.apply("set_hyperkey", spec, tick, |s| sink.sync_hyperkey(*s));
            }
            EffectCommand::SyncHotkeys(hotkeys) => {
                hotkeys_sync.apply("set_global_hotkeys", hotkeys, tick, |h| {
                    sink.sync_hotkeys(h)
                });
            }
            EffectCommand::ActivateApp(target) => sink.activate_app(&target),
            EffectCommand::PersistTheme(theme) => sink.persist_theme(&theme),
            EffectCommand::RefreshAfterWake => {
                refresh_sync.apply("refresh_after_wake", (), tick, |()| sink.refresh_input());
            }
            EffectCommand::RetryTick => {
                tick = tick.saturating_add(1);
                hyper_sync.retry_if_due("set_hyperkey", tick, |s| sink.sync_hyperkey(*s));
                hotkeys_sync.retry_if_due("set_global_hotkeys", tick, |h| sink.sync_hotkeys(h));
                refresh_sync.retry_if_due("refresh_after_wake", tick, |()| sink.refresh_input());
            }
            EffectCommand::Shutdown => {
                if let Err(err) = sink.sync_hyperkey(None) {
                    eprintln!("garyd: shutdown set_hyperkey(None) failed: {err}");
                }
                if let Err(err) = sink.sync_hotkeys(&BTreeSet::new()) {
                    eprintln!("garyd: shutdown set_global_hotkeys(empty) failed: {err}");
                }
                break;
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
