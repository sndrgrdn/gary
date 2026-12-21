#![allow(unsafe_code)]

//! Native, zero-subprocess macOS telemetry snapshots (Focus/DND stat-cached, Session RAII,
//! SCDynamicStore Wi-Fi, local UTC offset, NowPlaying, Notifications).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gary_types::{FocusSnapshot, SessionSnapshot};
use objc2_core_foundation::{CFBoolean, CFString};

use crate::cache::TtlCache;
use crate::spi;

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    mtime_nanos: u128,
    len: u64,
}

struct FocusPaths {
    assertions: PathBuf,
    mode_configurations: PathBuf,
}

struct FocusCache {
    assertions_stamp: FileStamp,
    configs_stamp: Option<FileStamp>,
    loaded_configs: Option<(FileStamp, Arc<BTreeMap<String, String>>)>,
    snapshot: FocusSnapshot,
}

static FOCUS_CACHE: Mutex<Option<FocusCache>> = Mutex::new(None);
static SESSION_CACHE: TtlCache<SessionSnapshot> = TtlCache::new(Duration::from_millis(250));
static FOCUS_PATHS: OnceLock<Option<FocusPaths>> = OnceLock::new();

fn focus_paths() -> Option<&'static FocusPaths> {
    FOCUS_PATHS
        .get_or_init(|| {
            #[expect(
                clippy::disallowed_methods,
                reason = "macOS Focus DB lives under HOME/Library/DoNotDisturb"
            )]
            std::env::var_os("HOME").map(|home| {
                let db = PathBuf::from(home)
                    .join("Library")
                    .join("DoNotDisturb")
                    .join("DB");
                FocusPaths {
                    assertions: db.join("Assertions.json"),
                    mode_configurations: db.join("ModeConfigurations.json"),
                }
            })
        })
        .as_ref()
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some(FileStamp {
        mtime_nanos,
        len: meta.len(),
    })
}

fn parse_active_focus_mode(assertions_json: &str) -> Option<String> {
    let json = serde_json::from_str::<serde_json::Value>(assertions_json).ok()?;
    let data = json.get("data")?.as_array()?;
    data.iter().find_map(|entry| {
        let recs = entry.get("storeAssertionRecords")?.as_array()?;
        recs.iter().find_map(|record| {
            record
                .get("assertionDetails")?
                .get("assertionDetailsModeIdentifier")?
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        })
    })
}

fn parse_mode_configurations(configs_json: &str) -> BTreeMap<String, String> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(configs_json) else {
        return BTreeMap::new();
    };
    let mut map = BTreeMap::new();
    let Some(data) = json.get("data").and_then(|d| d.as_array()) else {
        return map;
    };
    for entry in data {
        let Some(configs) = entry.get("modeConfigurations").and_then(|c| c.as_object()) else {
            continue;
        };
        for (key, cfg) in configs {
            let Some(mode) = cfg.get("mode") else {
                continue;
            };
            let Some(name) = mode
                .get("name")
                .and_then(|n| n.as_str())
                .map(str::trim)
                .filter(|n| !n.is_empty())
            else {
                continue;
            };
            let mode_id = mode
                .get("modeIdentifier")
                .and_then(|id| id.as_str())
                .map(str::trim)
                .filter(|id| !id.is_empty());
            if let Some(id) = mode_id {
                map.insert(id.to_owned(), name.to_owned());
            }
            let trimmed_key = key.trim();
            if !trimmed_key.is_empty() && mode_id != Some(trimmed_key) {
                map.entry(trimmed_key.to_owned())
                    .or_insert_with(|| name.to_owned());
            }
        }
    }
    map
}

fn title_case_word(word: &str) -> String {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(word.len());
    out.extend(first.to_uppercase());
    for c in chars {
        out.extend(c.to_lowercase());
    }
    out
}

fn fallback_focus_name(mode_id: &str) -> String {
    let trimmed = mode_id.trim();
    if trimmed.is_empty() {
        return "Focus".to_owned();
    }
    match trimmed {
        "com.apple.donotdisturb.mode.default" => return "Do Not Disturb".to_owned(),
        "com.apple.sleep.sleep-mode" => return "Sleep".to_owned(),
        "com.apple.focus.personal-time" => return "Personal".to_owned(),
        _ => {}
    }
    let last = trimmed
        .rsplit('.')
        .find(|segment| !segment.is_empty())
        .unwrap_or(trimmed);
    let words: Vec<String> = last
        .split(|c: char| c == '-' || c == '_' || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .map(title_case_word)
        .collect();
    if words.is_empty() {
        "Focus".to_owned()
    } else {
        words.join(" ")
    }
}

fn resolve_focus_name(mode_id: &str, mode_names: &BTreeMap<String, String>) -> String {
    mode_names
        .get(mode_id)
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .map_or_else(|| fallback_focus_name(mode_id), ToOwned::to_owned)
}

fn focus_snapshot_from_assertions(
    assertions_json: &str,
    resolve_name: impl FnOnce(&str) -> String,
) -> FocusSnapshot {
    let Some(active_mode) = parse_active_focus_mode(assertions_json) else {
        return FocusSnapshot {
            available: true,
            active: false,
            mode: None,
            name: None,
        };
    };
    let name = resolve_name(&active_mode);
    FocusSnapshot {
        available: true,
        active: true,
        mode: Some(active_mode),
        name: Some(name),
    }
}

/// Reads macOS Focus / Do Not Disturb active state, caching by `(mtime, len)` so steady-state
/// checks do 0 file opens and 0 JSON parses.
#[must_use]
pub fn focus_snapshot() -> FocusSnapshot {
    let Some(paths) = focus_paths() else {
        return FocusSnapshot::default();
    };
    let Some(assertions_stamp) = file_stamp(&paths.assertions) else {
        return FocusSnapshot {
            available: false,
            active: false,
            mode: None,
            name: None,
        };
    };
    let configs_stamp = file_stamp(&paths.mode_configurations);

    let mut loaded_configs: Option<(FileStamp, Arc<BTreeMap<String, String>>)> = None;
    {
        let lock = FOCUS_CACHE.lock();
        if let Ok(guard) = lock
            && let Some(ref c) = *guard
        {
            if c.assertions_stamp == assertions_stamp && c.configs_stamp == configs_stamp {
                return c.snapshot.clone();
            }
            if let Some((stamp, ref names)) = c.loaded_configs
                && Some(stamp) == configs_stamp
            {
                loaded_configs = Some((stamp, Arc::clone(names)));
            }
        }
    }

    let Ok(raw) = fs::read_to_string(&paths.assertions) else {
        return FocusSnapshot::default();
    };
    let snap = focus_snapshot_from_assertions(&raw, |active_mode| {
        if let Some((_, ref cached)) = loaded_configs {
            resolve_focus_name(active_mode, cached)
        } else if let Some(stamp) = configs_stamp
            && let Ok(cfg_raw) = fs::read_to_string(&paths.mode_configurations)
        {
            let (_, cached) =
                loaded_configs.insert((stamp, Arc::new(parse_mode_configurations(&cfg_raw))));
            resolve_focus_name(active_mode, cached)
        } else {
            fallback_focus_name(active_mode)
        }
    });

    let lock = FOCUS_CACHE.lock();
    if let Ok(mut guard) = lock {
        let prev = guard.replace(FocusCache {
            assertions_stamp,
            configs_stamp,
            loaded_configs,
            snapshot: snap.clone(),
        });
        drop(guard);
        drop(prev);
    }
    snap
}

/// Checks whether the macOS screen is locked (`CGSessionCopyCurrentDictionary`) with RAII + 250ms cache.
#[must_use]
pub fn session_snapshot() -> SessionSnapshot {
    SESSION_CACHE
        .get_or_refresh(|| -> SessionSnapshot {
            let Some(dict) = spi::cg_session_copy_dict() else {
                return SessionSnapshot::default();
            };
            let k_locked = CFString::from_str("CGSSessionScreenIsLocked");
            let k_on_console = CFString::from_str("kCGSSessionOnConsoleKey");
            let locked = dict
                .get(&k_locked)
                .and_then(|v| v.downcast::<CFBoolean>().ok())
                .is_some_and(|b| b.value());
            let active = dict
                .get(&k_on_console)
                .and_then(|v| v.downcast::<CFBoolean>().ok())
                .is_none_or(|b| b.value());
            SessionSnapshot { locked, active }
        })
        .as_ref()
        .clone()
}

/// Returns the local timezone offset from UTC in seconds via `localtime_r` (`tm_gmtoff`).
#[must_use]
pub fn local_utc_offset_secs() -> i32 {
    #[expect(
        clippy::disallowed_methods,
        reason = "macOS adapter queries local timezone offset at the OS boundary"
    )]
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().min(i64::MAX as u64) as libc::time_t);
    let mut tm = std::mem::MaybeUninit::<libc::tm>::zeroed();
    // SAFETY: `secs` and `tm` are valid aligned pointers for thread-safe `localtime_r`.
    let res = unsafe { libc::localtime_r(&raw const secs, tm.as_mut_ptr()) };
    if res.is_null() {
        return 0;
    }
    // SAFETY: `localtime_r` returned non-null, initializing `tm`.
    let tm = unsafe { tm.assume_init() };
    tm.tm_gmtoff as i32
}
