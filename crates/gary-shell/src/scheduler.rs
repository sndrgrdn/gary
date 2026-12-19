//! Zero-idle-wake `Condvar` deadline signal, config-directory fingerprint watcher, and Rune
//! `Shortcut` translation helpers for [`crate::live`].

use std::fs;
use std::path::Path;
use std::sync::{Condvar, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use gary_types::{Hotkey, Instant, WallTime};

/// Explicit scheduler phase; once `Shutdown`, deadlines are never mutated again.
pub(crate) enum SchedulerState {
    Running { next_wake: Option<Instant> },
    Shutdown,
}

pub(crate) struct SchedulerSignal {
    pub state: Mutex<SchedulerState>,
    pub cvar: Condvar,
}

impl SchedulerSignal {
    pub fn new(initial_wake: Option<Instant>) -> Self {
        Self {
            state: Mutex::new(SchedulerState::Running {
                next_wake: initial_wake,
            }),
            cvar: Condvar::new(),
        }
    }

    pub fn set_deadline(&self, deadline: Option<Instant>) {
        if let Ok(mut st) = self.state.lock()
            && let SchedulerState::Running { next_wake } = &mut *st
            && *next_wake != deadline
        {
            *next_wake = deadline;
            self.cvar.notify_one();
        }
    }

    pub fn shutdown(&self) {
        if let Ok(mut st) = self.state.lock()
            && !matches!(*st, SchedulerState::Shutdown)
        {
            *st = SchedulerState::Shutdown;
            self.cvar.notify_all();
        }
    }
}

/// Samples current wall-clock time at the OS event-loop boundary.
#[must_use]
pub fn now_wall() -> WallTime {
    #[expect(
        clippy::disallowed_methods,
        reason = "live runtime samples wall clock at the OS event-loop boundary"
    )]
    let micros = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros().min(i64::MAX as u128) as i64)
        .unwrap_or(0);
    WallTime::from_micros(micros)
}

/// Computes deterministic monotonic [`Instant`] relative to `origin`.
#[must_use]
pub fn monotonic_since(origin: std::time::Instant) -> Instant {
    let ns = origin.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
    Instant::from_nanos(ns)
}

pub(crate) fn config_dir_fingerprint(dir: &Path) -> u64 {
    let mut hash: u64 = 14_695_981_039_346_656_037;
    let watch_files = [
        dir.join("shell.json"),
        dir.join("theme.json"),
        dir.join("palette.toml"),
        dir.join("plugins"),
    ];
    for path in watch_files {
        if let Ok(meta) = fs::metadata(&path)
            && let Ok(mtime) = meta.modified()
            && let Ok(dur) = mtime.duration_since(UNIX_EPOCH)
        {
            hash ^= dur.as_nanos() as u64;
            hash = hash.wrapping_mul(1_099_511_628_211);
        }
    }
    hash
}

pub(crate) fn hotkey_to_rune_shortcut(
    hotkey: Hotkey,
) -> Result<rune::Shortcut, rune::ShortcutError> {
    let key = match hotkey.key().as_str() {
        "leftbracket" => "bracketleft",
        "rightbracket" => "bracketright",
        "grave" => "backquote",
        "forwarddelete" => "delete",
        "return" => "enter",
        other => other,
    };
    let accel = format!("{}+{key}", hotkey.modifiers());
    rune::Shortcut::parse_on(&accel, rune::KeyPlatform::Mac)
}

#[cfg(test)]
mod tests {
    use super::hotkey_to_rune_shortcut;
    use gary_types::{Hotkey, KeyName};

    #[test]
    fn hotkey_to_rune_shortcut_accepts_every_key_name_and_punctuation_chord() {
        for raw in [
            "hyper+m",
            "hyper+return",
            "hyper+shift+\\",
            "hyper+shift+[",
            "hyper+shift+]",
            "hyper+`",
            "hyper+;",
            "hyper+/",
            "hyper+shift+space",
            "cmd+k",
            "ctrl+alt+return",
            "cmd+escape",
            "cmd+backspace",
            "cmd+forwarddelete",
            "cmd+left",
            "cmd+f1",
        ] {
            let hk = Hotkey::parse(raw).expect("valid hotkey");
            assert!(
                hotkey_to_rune_shortcut(hk).is_ok(),
                "Rune should parse translated hotkey {raw} -> {hk}"
            );
        }
        for &name in KeyName::ALL_NAMES {
            let hk = Hotkey::parse(&format!("hyper+{name}")).expect("valid key name");
            assert!(
                hotkey_to_rune_shortcut(hk).is_ok(),
                "Rune should parse hyper+{name} -> {hk}"
            );
        }
    }
}
