#![allow(unsafe_code)]

//! Native, zero-subprocess macOS telemetry snapshots (Focus/DND stat-cached, Session RAII,
//! SCDynamicStore Wi-Fi, local UTC offset, NowPlaying, Notifications).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gary_types::{FocusSnapshot, NotificationPost, SessionSnapshot};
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
    loaded_configs: Option<(FileStamp, BTreeMap<String, String>)>,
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
    for c in first.to_uppercase() {
        out.push(c);
    }
    for c in chars {
        for lc in c.to_lowercase() {
            out.push(lc);
        }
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

    let mut loaded_configs = None;
    if let Ok(guard) = FOCUS_CACHE.lock()
        && let Some(ref c) = *guard
    {
        if c.assertions_stamp == assertions_stamp && c.configs_stamp == configs_stamp {
            return c.snapshot.clone();
        }
        if let Some((stamp, ref names)) = c.loaded_configs
            && Some(stamp) == configs_stamp
        {
            loaded_configs = Some((stamp, names.clone()));
        }
    }

    let snap = match fs::read_to_string(&paths.assertions) {
        Ok(raw) => focus_snapshot_from_assertions(&raw, |active_mode| {
            if let Some((_, ref cached)) = loaded_configs {
                resolve_focus_name(active_mode, cached)
            } else if let Some(stamp) = configs_stamp {
                let parsed = fs::read_to_string(&paths.mode_configurations)
                    .map(|cfg_raw| parse_mode_configurations(&cfg_raw))
                    .unwrap_or_default();
                let (_, cached) = loaded_configs.insert((stamp, parsed));
                resolve_focus_name(active_mode, cached)
            } else {
                fallback_focus_name(active_mode)
            }
        }),
        Err(_) => FocusSnapshot::default(),
    };

    if let Ok(mut guard) = FOCUS_CACHE.lock() {
        *guard = Some(FocusCache {
            assertions_stamp,
            configs_stamp,
            loaded_configs,
            snapshot: snap.clone(),
        });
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

/// Posts a user notification via `osascript display notification` with control-char sanitization.
pub fn post_notification(post: &NotificationPost) -> Result<(), String> {
    let esc = |s: &str| {
        s.chars()
            .filter(|c| !c.is_control() || *c == ' ')
            .collect::<String>()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
    };
    let body = post.body.as_deref().unwrap_or("");
    let mut script = format!(
        "display notification \"{}\" with title \"{}\"",
        esc(body),
        esc(&post.title)
    );
    if let Some(ref sub) = post.subtitle
        && !sub.is_empty()
    {
        script.push_str(&format!(" subtitle \"{}\"", esc(sub)));
    }
    if post.sound {
        script.push_str(" sound name \"default\"");
    }
    let status = Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(&script)
        .status()
        .map_err(|e| format!("notification failed: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("osascript notification exited with {status}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_MODE_CONFIGS: &str = r#"{
        "data": [
            {
                "modeConfigurations": {
                    "com.apple.donotdisturb.mode.default": {
                        "mode": {
                            "name": "Do Not Disturb",
                            "modeIdentifier": "com.apple.donotdisturb.mode.default"
                        }
                    },
                    "com.apple.focus.work": {
                        "mode": {
                            "name": "Work",
                            "modeIdentifier": "com.apple.focus.work"
                        }
                    },
                    "com.apple.sleep.sleep-mode": {
                        "mode": {
                            "name": "Sleep",
                            "modeIdentifier": "com.apple.sleep.sleep-mode"
                        }
                    },
                    "com.apple.donotdisturb.mode.custom.1234": {
                        "mode": {
                            "name": "Deep Focus",
                            "modeIdentifier": "com.apple.donotdisturb.mode.custom.1234"
                        }
                    },
                    "com.example.key-only": {
                        "mode": {
                            "name": "Studio"
                        }
                    },
                    "com.example.blank-name": {
                        "mode": {
                            "name": "   ",
                            "modeIdentifier": "com.example.blank-name"
                        }
                    }
                }
            }
        ]
    }"#;

    #[test]
    fn parse_mode_configurations_extracts_named_modes_and_skips_blank_names() {
        let map = parse_mode_configurations(SAMPLE_MODE_CONFIGS);
        assert_eq!(
            map.get("com.apple.donotdisturb.mode.default")
                .map(String::as_str),
            Some("Do Not Disturb")
        );
        assert_eq!(
            map.get("com.apple.focus.work").map(String::as_str),
            Some("Work")
        );
        assert_eq!(
            map.get("com.apple.sleep.sleep-mode").map(String::as_str),
            Some("Sleep")
        );
        assert_eq!(
            map.get("com.apple.donotdisturb.mode.custom.1234")
                .map(String::as_str),
            Some("Deep Focus")
        );
        assert_eq!(
            map.get("com.example.key-only").map(String::as_str),
            Some("Studio")
        );
        assert!(!map.contains_key("com.example.blank-name"));
    }

    #[test]
    fn parse_mode_configurations_handles_malformed_or_missing_sections() {
        assert!(parse_mode_configurations("").is_empty());
        assert!(parse_mode_configurations("{not json").is_empty());
        assert!(parse_mode_configurations(r#"{"data": []}"#).is_empty());
        assert!(parse_mode_configurations(r#"{"data": [{}]}"#).is_empty());
    }

    #[test]
    fn resolve_focus_name_uses_configured_names_then_readable_fallbacks() {
        let map = parse_mode_configurations(SAMPLE_MODE_CONFIGS);
        assert_eq!(
            resolve_focus_name("com.apple.donotdisturb.mode.default", &map),
            "Do Not Disturb"
        );
        assert_eq!(resolve_focus_name("com.apple.focus.work", &map), "Work");
        assert_eq!(
            resolve_focus_name("com.apple.donotdisturb.mode.custom.1234", &map),
            "Deep Focus"
        );

        let empty = BTreeMap::new();
        assert_eq!(
            resolve_focus_name("com.apple.donotdisturb.mode.default", &empty),
            "Do Not Disturb"
        );
        assert_eq!(
            resolve_focus_name("com.apple.sleep.sleep-mode", &empty),
            "Sleep"
        );
        assert_eq!(
            resolve_focus_name("com.apple.focus.personal-time", &empty),
            "Personal"
        );
        assert_eq!(resolve_focus_name("com.apple.focus.work", &empty), "Work");
        assert_eq!(
            resolve_focus_name("com.apple.focus.reduce-interruptions", &empty),
            "Reduce Interruptions"
        );
        assert_eq!(
            resolve_focus_name("com.example.mode.study_time", &empty),
            "Study Time"
        );
        assert_eq!(resolve_focus_name("   ", &empty), "Focus");
        assert_eq!(resolve_focus_name("com.example.---", &empty), "Focus");
    }

    #[test]
    fn focus_snapshot_from_assertions_resolves_active_inactive_and_malformed() {
        let map = parse_mode_configurations(SAMPLE_MODE_CONFIGS);

        let active_dnd = r#"{
            "data": [{
                "storeAssertionRecords": [{
                    "assertionDetails": {
                        "assertionDetailsModeIdentifier": "com.apple.donotdisturb.mode.default"
                    }
                }]
            }]
        }"#;
        let snap = focus_snapshot_from_assertions(active_dnd, |id| resolve_focus_name(id, &map));
        assert_eq!(
            snap,
            FocusSnapshot {
                available: true,
                active: true,
                mode: Some("com.apple.donotdisturb.mode.default".to_owned()),
                name: Some("Do Not Disturb".to_owned()),
            }
        );

        let active_custom = r#"{
            "data": [{
                "storeAssertionRecords": [{
                    "assertionDetails": {
                        "assertionDetailsModeIdentifier": "com.apple.donotdisturb.mode.custom.1234"
                    }
                }]
            }]
        }"#;
        let snap_custom =
            focus_snapshot_from_assertions(active_custom, |id| resolve_focus_name(id, &map));
        assert_eq!(snap_custom.name.as_deref(), Some("Deep Focus"));
        assert_eq!(
            snap_custom.mode.as_deref(),
            Some("com.apple.donotdisturb.mode.custom.1234")
        );

        let empty = BTreeMap::new();
        let snap_fallback =
            focus_snapshot_from_assertions(active_dnd, |id| resolve_focus_name(id, &empty));
        assert_eq!(snap_fallback.name.as_deref(), Some("Do Not Disturb"));

        let inactive = r#"{"data": [{"storeAssertionRecords": []}]}"#;
        assert_eq!(
            focus_snapshot_from_assertions(inactive, |id| resolve_focus_name(id, &map)),
            FocusSnapshot {
                available: true,
                active: false,
                mode: None,
                name: None,
            }
        );

        assert_eq!(
            focus_snapshot_from_assertions("{invalid", |id| resolve_focus_name(id, &map)),
            FocusSnapshot {
                available: true,
                active: false,
                mode: None,
                name: None,
            }
        );
    }
}
