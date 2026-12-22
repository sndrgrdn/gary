#![allow(unsafe_code)]

//! Running/installed macOS application activation and focus restoration (`NSWorkspace`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::Duration;

use block2::RcBlock;
use gary_types::{InstalledApp, Pid};
use objc2::rc::autoreleasepool;
use objc2_app_kit::{
    NSApplicationActivationOptions, NSPasteboard, NSPasteboardTypeString, NSRunningApplication,
    NSWorkspace, NSWorkspaceOpenConfiguration,
};
use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType};
use objc2_core_graphics::{CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID};
use objc2_foundation::{NSBundle, NSError, NSString, NSURL};

const LAUNCH_SERVICES_TIMEOUT: Duration = Duration::from_secs(5);

fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        #[expect(
            clippy::disallowed_methods,
            reason = "macOS app path expansion resolves HOME at the OS adapter layer"
        )]
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(raw)
}

fn is_path_target(target: &str) -> bool {
    target.starts_with('/') || target.starts_with("~/") || target.ends_with(".app")
}

fn is_bundle_id_target(target: &str) -> bool {
    target.contains('.') && !is_path_target(target) && !target.contains('/')
}

fn canonical_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Activates or launches an app via LaunchServices (`NSWorkspace::openApplicationAtURL`),
/// which works reliably from headless/accessory processes on macOS 14+ and reports real errors.
fn open_app_via_launch_services(ws: &NSWorkspace, url: &NSURL, target: &str) -> Result<(), String> {
    let config = NSWorkspaceOpenConfiguration::configuration();
    config.setActivates(true);

    let (tx, rx) = mpsc::sync_channel::<Result<(), String>>(1);
    let block = RcBlock::new(move |app: *mut NSRunningApplication, err: *mut NSError| {
        autoreleasepool(|_| {
            // SAFETY: LaunchServices passes either a valid borrowed `NSError`, a valid borrowed
            // `NSRunningApplication`, or both null for the duration of the completion handler.
            let res = unsafe {
                if let Some(e) = err.as_ref() {
                    Err(e.localizedDescription().to_string())
                } else if !app.is_null() {
                    Ok(())
                } else {
                    Err("LaunchServices returned neither application nor error".to_owned())
                }
            };
            drop(tx.try_send(res));
        });
    });

    ws.openApplicationAtURL_configuration_completionHandler(url, &config, Some(&block));
    match rx.recv_timeout(LAUNCH_SERVICES_TIMEOUT) {
        Ok(res) => res,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            Err(format!("timed out activating {target} via LaunchServices"))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(format!(
            "LaunchServices completion dropped without response for {target}"
        )),
    }
}

fn open_app_dock_style(target: &str) -> Result<(), String> {
    let ws = NSWorkspace::sharedWorkspace();

    if is_path_target(target) {
        let expanded = expand_tilde(target);
        if !expanded.exists() {
            return Err(format!("no app at {}", expanded.display()));
        }
        let ns_path = NSString::from_str(&expanded.to_string_lossy());
        let url = NSURL::fileURLWithPath(&ns_path);
        return open_app_via_launch_services(&ws, &url, target);
    }

    if is_bundle_id_target(target) {
        let ns_id = NSString::from_str(target);
        let Some(url) = ws.URLForApplicationWithBundleIdentifier(&ns_id) else {
            return Err(format!("no app with bundle id {target}"));
        };
        return open_app_via_launch_services(&ws, &url, target);
    }

    let status = Command::new("/usr/bin/open")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .arg("-a")
        .arg(target)
        .status()
        .map_err(|e| format!("failed to open {target}: {e}"))?;
    if !status.success() {
        return Err(format!("open -a {target} exited with {status}"));
    }
    Ok(())
}

fn matches_app(app: &NSRunningApplication, needle: &str, canonical_target: Option<&Path>) -> bool {
    if let Some(target_path) = canonical_target {
        return app
            .bundleURL()
            .and_then(|u| u.path())
            .is_some_and(|p| canonical_path(Path::new(&p.to_string())) == target_path);
    }
    app.bundleIdentifier()
        .is_some_and(|b| b.to_string().eq_ignore_ascii_case(needle))
        || app
            .localizedName()
            .is_some_and(|n| n.to_string().eq_ignore_ascii_case(needle))
}

fn find_running_app(target: &str) -> Option<objc2::rc::Retained<NSRunningApplication>> {
    if is_bundle_id_target(target) {
        let ns_id = NSString::from_str(target);
        let matches = NSRunningApplication::runningApplicationsWithBundleIdentifier(&ns_id);
        let mut fallback = None;
        for app in matches.iter() {
            if app.isTerminated() {
                continue;
            }
            if app.isActive() {
                return Some(app);
            }
            if fallback.is_none() {
                fallback = Some(app);
            }
        }
        return fallback;
    }

    let ws = NSWorkspace::sharedWorkspace();
    let canonical_target = is_path_target(target).then(|| canonical_path(&expand_tilde(target)));
    let mut fallback = None;
    for app in ws.runningApplications().iter() {
        if app.isTerminated() || !matches_app(&app, target, canonical_target.as_deref()) {
            continue;
        }
        if app.isActive() {
            return Some(app);
        }
        if fallback.is_none() {
            fallback = Some(app);
        }
    }
    fallback
}

fn has_onscreen_window(pid: i32) -> bool {
    let opts = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(list_raw) = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) else {
        return false;
    };
    let pid_key = CFString::from_str("kCGWindowOwnerPID");
    let layer_key = CFString::from_str("kCGWindowLayer");
    let count = list_raw.count();
    for i in 0..count {
        // SAFETY: `i < count` within valid `CFArray` returned by `CGWindowListCopyWindowInfo`.
        let elem = unsafe { list_raw.value_at_index(i) };
        let Some(nn) = std::ptr::NonNull::new(elem.cast_mut()) else {
            continue;
        };
        // SAFETY: Borrowed element from `CFArray` while `list_raw` is alive.
        let etype: &CFType = unsafe { nn.cast().as_ref() };
        let Some(raw_dict) = etype.downcast_ref::<CFDictionary>() else {
            continue;
        };
        // SAFETY: Window list entries are `CFDictionary<CFString, CFType>`.
        let dict: &CFDictionary<CFString, CFType> =
            unsafe { &*(raw_dict as *const CFDictionary as *const CFDictionary<CFString, CFType>) };
        let cf_i64 = |k: &CFString| {
            dict.get(k)
                .and_then(|v| v.downcast::<CFNumber>().ok())
                .and_then(|n| n.as_i64())
        };
        if cf_i64(&pid_key) == Some(i64::from(pid)) && cf_i64(&layer_key) == Some(0) {
            return true;
        }
    }
    false
}

/// Activates an application via LaunchServices (works from headless/accessory `garyd` on
/// macOS 14+ where `activateWithOptions` silently fails) and propagates activation errors.
pub fn activate_app(target: &str) -> Result<(), String> {
    autoreleasepool(|_| {
        let ws = NSWorkspace::sharedWorkspace();
        if let Some(app) = find_running_app(target) {
            let pid = app.processIdentifier();
            if app.isActive() && !app.isHidden() && has_onscreen_window(pid) {
                return Ok(());
            }
            if app.isHidden() {
                let _ = app.unhide();
            }
            if let Some(url) = app.bundleURL() {
                return open_app_via_launch_services(&ws, &url, target);
            }
            #[allow(deprecated)]
            let activated =
                app.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps);
            if activated {
                return Ok(());
            }
            return Err(format!("failed to activate {target}"));
        }
        open_app_dock_style(target)
    })
}

/// Restores focus to a previously active process by PID.
pub fn restore_app_focus(pid: Pid) -> bool {
    autoreleasepool(|_| {
        let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid.get())
        else {
            return false;
        };
        if let Some(url) = app.bundleURL() {
            let ws = NSWorkspace::sharedWorkspace();
            return open_app_via_launch_services(&ws, &url, &format!("pid {}", pid.get())).is_ok();
        }
        #[allow(deprecated)]
        app.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps)
    })
}

fn read_bundle_id(app_path: &Path) -> Option<String> {
    if !app_path.join("Contents/Info.plist").exists() {
        return None;
    }
    autoreleasepool(|_| {
        let ns_path = NSString::from_str(&app_path.to_string_lossy());
        let url = NSURL::fileURLWithPath(&ns_path);
        let bundle = NSBundle::bundleWithURL(&url)?;
        bundle.bundleIdentifier().map(|id| id.to_string())
    })
}

fn scan_apps_dir(dir: &Path, remaining_depth: u8, by_name: &mut BTreeMap<String, InstalledApp>) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut entries = Vec::new();
    for entry in read_dir.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        entries.push((name, entry.path(), file_type));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let mut subdirs = Vec::new();
    for (name, path, file_type) in entries {
        if name.starts_with('.') {
            continue;
        }
        if let Some(display_name) = name.strip_suffix(".app") {
            if display_name.is_empty() {
                continue;
            }
            let is_bundle_dir = file_type.is_dir() || (file_type.is_symlink() && path.is_dir());
            if !is_bundle_dir {
                continue;
            }
            let key = display_name.to_lowercase();
            by_name.entry(key).or_insert_with(|| InstalledApp {
                name: display_name.to_owned(),
                bundle_id: read_bundle_id(&path),
                path: path.to_string_lossy().into_owned(),
            });
        } else if remaining_depth > 0 && file_type.is_dir() {
            subdirs.push(path);
        }
    }
    for subdir in subdirs {
        scan_apps_dir(&subdir, remaining_depth - 1, by_name);
    }
}

/// Scans `roots` up to depth 2 for `.app` bundles, deduplicating by lowercase app name
/// (preserving the first seen root) and returning entries sorted alphabetically.
#[must_use]
pub fn scan_installed_apps_in(roots: &[PathBuf]) -> Vec<InstalledApp> {
    let mut by_name: BTreeMap<String, InstalledApp> = BTreeMap::new();
    for root in roots {
        scan_apps_dir(root, 1, &mut by_name);
    }
    by_name.into_values().collect()
}

static APPS_CACHE: Mutex<Option<Vec<InstalledApp>>> = Mutex::new(None);
static APPS_WATCH: OnceLock<Option<crate::kqueue_watch::SharedDirWatchHandle>> = OnceLock::new();

fn standard_app_roots() -> Vec<PathBuf> {
    let mut roots = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Applications/Utilities"),
    ];
    #[expect(
        clippy::disallowed_methods,
        reason = "macOS installed app discovery resolves HOME at the OS adapter layer"
    )]
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join("Applications"));
    }
    roots
}

fn refresh_apps_cache(roots: &[PathBuf]) {
    let scanned = scan_installed_apps_in(roots);
    let lock = APPS_CACHE.lock();
    if let Ok(mut guard) = lock {
        let prev = guard.replace(scanned);
        drop(guard);
        drop(prev);
    }
}

/// Starts the background macOS apps cache scanner and `0 Hz` `kqueue` watcher on app directories.
pub(crate) fn ensure_apps_cache_started() {
    let _ = APPS_WATCH.get_or_init(|| {
        let roots = standard_app_roots();
        let initial_roots = roots.clone();
        drop(
            std::thread::Builder::new()
                .name("gary-apps-scan".to_owned())
                .spawn(move || refresh_apps_cache(&initial_roots)),
        );
        let watch_roots = roots.clone();
        crate::kqueue_watch::watch_dir_shared(roots, move || {
            refresh_apps_cache(&watch_roots);
        })
    });
}

/// Returns the cached installed macOS applications without scanning on the caller's thread.
///
/// Starts a background scan and `0 Hz` `kqueue` directory watcher on first call.
#[must_use]
pub fn scan_installed_apps() -> Vec<InstalledApp> {
    ensure_apps_cache_started();
    let guard = APPS_CACHE.lock();
    guard.ok().and_then(|slot| slot.clone()).unwrap_or_default()
}

/// Reveals an existing file or application bundle in Finder via `/usr/bin/open -R`.
pub fn reveal_in_finder(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("reveal_in_finder requires a non-empty path".to_owned());
    }
    let expanded = expand_tilde(path);
    if !expanded.exists() {
        return Err(format!("path does not exist: {}", expanded.display()));
    }
    let status = Command::new("/usr/bin/open")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .arg("-R")
        .arg(&expanded)
        .status()
        .map_err(|e| format!("failed to reveal {}: {e}", expanded.display()))?;
    if !status.success() {
        return Err(format!(
            "open -R {} exited with {status}",
            expanded.display()
        ));
    }
    Ok(())
}

/// Writes UTF-8 text to the macOS general pasteboard.
#[must_use]
pub fn write_clipboard_text(text: &str) -> bool {
    autoreleasepool(|_| {
        let pasteboard = NSPasteboard::generalPasteboard();
        let _ = pasteboard.clearContents();
        let ns_text = NSString::from_str(text);
        // SAFETY: `NSPasteboardTypeString` is an immutable AppKit string constant symbol.
        let data_type = unsafe { NSPasteboardTypeString };
        pasteboard.setString_forType(&ns_text, data_type)
    })
}

const MAX_CLIPBOARD_UTF16: usize = 4096;

fn ns_string_prefix(ns_str: &NSString, max_utf16: usize) -> String {
    let len = ns_str.len_utf16();
    if len <= max_utf16 {
        return ns_str.to_string();
    }
    let mut end = max_utf16;
    if end > 0 && (0xD800..=0xDBFF).contains(&ns_str.characterAtIndex(end - 1)) {
        end -= 1;
    }
    ns_str.substringToIndex(end).to_string()
}

/// Reads plain UTF-8 text from the macOS general pasteboard, capped to a bounded prefix.
#[must_use]
pub fn read_clipboard_text() -> Option<String> {
    autoreleasepool(|_| {
        let pasteboard = NSPasteboard::generalPasteboard();
        // SAFETY: `NSPasteboardTypeString` is an immutable AppKit string constant symbol.
        let data_type = unsafe { NSPasteboardTypeString };
        pasteboard
            .stringForType(data_type)
            .map(|ns_str| ns_string_prefix(&ns_str, MAX_CLIPBOARD_UTF16))
    })
}

const ALLOWED_URL_SCHEMES: &[&str] = &[
    "https://",
    "http://",
    "zoommtg://",
    "msteams://",
    "facetime://",
    "webex://",
    "calshow:",
];

/// Opens an allow-listed URL (video meeting link, `calshow:`, `http`, or `https`).
pub fn open_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !ALLOWED_URL_SCHEMES.iter().any(|s| lower.starts_with(s)) {
        return Err(format!(
            "refusing to open unsupported URL scheme: {trimmed}"
        ));
    }
    let status = Command::new("/usr/bin/open")
        .arg("--")
        .arg(trimmed)
        .status()
        .map_err(|e| format!("failed to run /usr/bin/open: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("open failed with {status}"))
    }
}

/// Writes `text` to the clipboard and synthesizes `Cmd+V` into the previously active app when
/// Accessibility post-event access is granted.
#[must_use]
pub fn paste_text(text: &str) -> bool {
    use objc2_core_graphics::{
        CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    };

    const K_VK_ANSI_V: u16 = 9;

    if !write_clipboard_text(text) {
        return false;
    }
    if !crate::spi::cg_preflight_post_event() {
        return false;
    }
    let src = CGEventSource::new(CGEventSourceStateID::HIDSystemState);
    for down in [true, false] {
        let Some(ev) = CGEvent::new_keyboard_event(src.as_deref(), K_VK_ANSI_V, down) else {
            return false;
        };
        CGEvent::set_flags(Some(&ev), CGEventFlags::MaskCommand);
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&ev));
    }
    true
}

/// Encodes straight-alpha RGBA8 pixels as PNG and places them on the macOS general pasteboard.
#[must_use]
pub fn write_clipboard_image_png(rgba: &[u8], width: u32, height: u32) -> bool {
    let Some(bytes) = crate::imageio::encode_rgba_png(rgba, width, height) else {
        return false;
    };
    autoreleasepool(|_| {
        let Some(data_cls) = objc2::runtime::AnyClass::get(c"NSData") else {
            return false;
        };
        // SAFETY: Valid byte slice passed to `+dataWithBytes:length:`.
        let data: Option<objc2::rc::Retained<objc2::runtime::AnyObject>> = unsafe {
            objc2::msg_send![data_cls, dataWithBytes: bytes.as_ptr(), length: bytes.len()]
        };
        let Some(data) = data else {
            return false;
        };
        let pasteboard = NSPasteboard::generalPasteboard();
        let _ = pasteboard.clearContents();
        let png_type = NSString::from_str("public.png");
        // SAFETY: Calls standard `NSPasteboard -setData:forType:` with live `NSData` and UTI.
        unsafe { objc2::msg_send![&*pasteboard, setData: &*data, forType: &*png_type] }
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use objc2_foundation::NSString;
    use tear_pbt::prelude::*;

    use super::{MAX_CLIPBOARD_UTF16, ns_string_prefix, scan_installed_apps_in};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    fn fresh_temp_dir(label: &str) -> PathBuf {
        let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "gary-apps-scan-{label}-{}-{id}",
            std::process::id()
        ));
        drop(fs::remove_dir_all(&dir));
        fs::create_dir_all(&dir).expect("create temp root");
        dir
    }

    #[tear_pbt::test]
    fn scan_respects_depth_two_dedup_and_order() {
        let app_names = gens::constant_from([
            "Alpha", "Bravo", "Charlie", "Delta", "Echo", "Foxtrot", "Golf", "Hotel",
        ]);
        property(
            gens::tuple((
                gens::vec(app_names.clone(), 0..=4),
                gens::vec(app_names.clone(), 0..=4),
                gens::vec(app_names.clone(), 0..=4),
                gens::vec(app_names, 0..=3),
            )),
            |_cx, (root1_top, root1_sub, root2_top, deep_names)| {
                let base = fresh_temp_dir("pbt");
                let r1 = base.join("root1");
                let r2 = base.join("root2");
                let sub = r1.join("Chrome Apps.localized");
                let deep = sub.join("Nested");
                fs::create_dir_all(&deep).expect("create deep dir");
                fs::create_dir_all(&r2).expect("create root2");

                for name in &root1_top {
                    fs::create_dir_all(r1.join(format!("{name}.app"))).expect("r1 app");
                }
                for name in &root1_sub {
                    fs::create_dir_all(sub.join(format!("{name}.app"))).expect("sub app");
                }
                for name in &root2_top {
                    fs::create_dir_all(r2.join(format!("{name}.app"))).expect("r2 app");
                }
                for name in &deep_names {
                    fs::create_dir_all(deep.join(format!("{name}.app"))).expect("deep app");
                }

                let found = scan_installed_apps_in(&[r1.clone(), r2.clone()]);
                let found_again = scan_installed_apps_in(&[r1.clone(), r2.clone()]);
                prop_assert_eq!(&found, &found_again);

                let keys: Vec<String> = found.iter().map(|a| a.name.to_lowercase()).collect();
                let mut sorted_keys = keys.clone();
                sorted_keys.sort();
                sorted_keys.dedup();
                prop_assert_eq!(keys, sorted_keys);

                for app in &found {
                    prop_assert!(!app.path.contains("/Nested/"));
                }

                for name in &root1_top {
                    let hit = found
                        .iter()
                        .find(|a| a.name.eq_ignore_ascii_case(name))
                        .expect("top-level root1 app present");
                    let expected = r1.join(format!("{name}.app"));
                    prop_assert_eq!(hit.path.as_str(), expected.to_string_lossy().as_ref());
                }

                for name in &root1_sub {
                    prop_assert!(found.iter().any(|a| a.name.eq_ignore_ascii_case(name)));
                }
                for name in &root2_top {
                    prop_assert!(found.iter().any(|a| a.name.eq_ignore_ascii_case(name)));
                }
                for name in &deep_names {
                    let in_shallow = root1_top.contains(name)
                        || root1_sub.contains(name)
                        || root2_top.contains(name);
                    if !in_shallow {
                        prop_assert!(!found.iter().any(|a| a.name.eq_ignore_ascii_case(name)));
                    }
                }

                drop(fs::remove_dir_all(&base));
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn ns_string_prefix_caps_utf16_without_splitting_surrogates() {
        property(
            gens::tuple((
                gens::usize_range(0..=32),
                gens::usize_range(0..=24),
                gens::bool(),
            )),
            |_cx, (prefix_ascii, cap, use_emoji)| {
                let unit = if use_emoji { "😀" } else { "é" };
                let mut raw = "a".repeat(prefix_ascii);
                for _ in 0..20 {
                    raw.push_str(unit);
                }
                let ns = NSString::from_str(&raw);
                let out = ns_string_prefix(&ns, cap);
                let out_utf16 = out.encode_utf16().count();
                prop_assert!(out_utf16 <= cap);
                prop_assert!(raw.starts_with(&out));
                if ns.len_utf16() <= cap {
                    prop_assert_eq!(out, raw);
                } else {
                    let next_len = raw
                        .get(out.len()..)
                        .and_then(|tail| tail.chars().next())
                        .map_or(0, char::len_utf16);
                    prop_assert!(out_utf16 + next_len > cap);
                }
                let big_cap = MAX_CLIPBOARD_UTF16;
                let huge = "x".repeat(big_cap + 256);
                let huge_ns = NSString::from_str(&huge);
                prop_assert_eq!(
                    ns_string_prefix(&huge_ns, big_cap).encode_utf16().count(),
                    big_cap
                );
            },
        )
        .check();
    }
}
