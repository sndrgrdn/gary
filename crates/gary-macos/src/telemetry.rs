#![allow(unsafe_code)]

//! Native, zero-subprocess macOS telemetry snapshots (Focus/DND stat-cached, local UTC offset).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use gary_types::FocusSnapshot;
use serde::Deserialize;

#[derive(Deserialize)]
struct AssertionsFile<'a> {
    #[serde(borrow, default)]
    data: Vec<AssertionsData<'a>>,
}

#[derive(Deserialize)]
struct AssertionsData<'a> {
    #[serde(borrow, rename = "storeAssertionRecords", default)]
    store_assertion_records: Vec<AssertionRecord<'a>>,
}

#[derive(Deserialize)]
struct AssertionRecord<'a> {
    #[serde(borrow, rename = "assertionDetails")]
    assertion_details: Option<AssertionDetails<'a>>,
}

#[derive(Deserialize)]
struct AssertionDetails<'a> {
    #[serde(borrow, rename = "assertionDetailsModeIdentifier")]
    mode_identifier: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct ModeConfigurationsFile<'a> {
    #[serde(borrow, default)]
    data: Vec<ModeConfigurationsData<'a>>,
}

#[derive(Deserialize)]
struct ModeConfigurationsData<'a> {
    #[serde(borrow, rename = "modeConfigurations", default)]
    mode_configurations: BTreeMap<Cow<'a, str>, ModeConfigurationEntry<'a>>,
}

#[derive(Deserialize)]
struct ModeConfigurationEntry<'a> {
    #[serde(borrow)]
    mode: Option<ModeInfo<'a>>,
}

#[derive(Deserialize)]
struct ModeInfo<'a> {
    #[serde(borrow)]
    name: Option<Cow<'a, str>>,
    #[serde(borrow, rename = "modeIdentifier")]
    mode_identifier: Option<Cow<'a, str>>,
}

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
    let parsed = serde_json::from_str::<AssertionsFile<'_>>(assertions_json).ok()?;
    parsed.data.into_iter().find_map(|entry| {
        entry.store_assertion_records.into_iter().find_map(|rec| {
            rec.assertion_details?
                .mode_identifier
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        })
    })
}

fn parse_mode_configurations(configs_json: &str) -> BTreeMap<String, String> {
    let Ok(parsed) = serde_json::from_str::<ModeConfigurationsFile<'_>>(configs_json) else {
        return BTreeMap::new();
    };
    let mut map = BTreeMap::new();
    for entry in parsed.data {
        for (key, cfg) in entry.mode_configurations {
            let Some(mode) = cfg.mode else {
                continue;
            };
            let Some(name) = mode
                .name
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
            else {
                continue;
            };
            let mode_id = mode
                .mode_identifier
                .as_deref()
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

/// Registers `~/Library/DoNotDisturb/DB` on the shared `gary-fs-watch` `kqueue` thread (`0 Hz` idle).
pub(crate) fn ensure_focus_watcher() {
    static HANDLE: OnceLock<Option<crate::kqueue_watch::SharedDirWatchHandle>> = OnceLock::new();
    let _ = HANDLE.get_or_init(|| {
        let paths = focus_paths()?;
        let dir = paths.assertions.parent().map(Path::to_path_buf)?;
        crate::kqueue_watch::watch_dir_shared(vec![dir], || {
            crate::feed_wake::notify(gary_types::CapabilityName::Focus);
        })
    });
}

/// Registers system clock, timezone, and wake notifications to refresh the minute-aligned clock.
pub(crate) fn ensure_clock_observers() {
    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::rc::autoreleasepool;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;

    static REGISTERED: OnceLock<()> = OnceLock::new();
    let _ = REGISTERED.get_or_init(|| {
        autoreleasepool(|_| {
            let register = |center: *mut AnyObject, name: &str| {
                if center.is_null() {
                    return;
                }
                let ns_name = NSString::from_str(name);
                let block = RcBlock::new(move |_note: *mut AnyObject| {
                    crate::feed_wake::notify(gary_types::CapabilityName::Clock);
                });
                let nil: *const AnyObject = std::ptr::null();
                // SAFETY: `center` is a checked non-null `NSNotificationCenter`, `ns_name` is a
                // valid `NSString`, and `block` is copied by Foundation inside this autoreleasepool.
                unsafe {
                    let _: *mut AnyObject = msg_send![
                        center,
                        addObserverForName: &*ns_name,
                        object: nil,
                        queue: nil,
                        usingBlock: &*block
                    ];
                }
            };
            if let Some(nc_cls) = AnyClass::get(c"NSNotificationCenter") {
                // SAFETY: `NSNotificationCenter.defaultCenter` returns a valid singleton inside an autoreleasepool.
                let nc: *mut AnyObject = unsafe { msg_send![nc_cls, defaultCenter] };
                register(nc, "NSSystemClockDidChangeNotification");
                register(nc, "NSSystemTimeZoneDidChangeNotification");
            }
            let ws = NSWorkspace::sharedWorkspace();
            // SAFETY: `ws` is a valid `NSWorkspace` singleton; `notificationCenter` returns its valid center.
            let ws_nc: *mut AnyObject = unsafe { msg_send![&*ws, notificationCenter] };
            register(ws_nc, "NSWorkspaceDidWakeNotification");
        });
    });
}
