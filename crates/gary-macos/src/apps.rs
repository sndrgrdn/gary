#![allow(unsafe_code)]

//! Running/installed macOS application enumeration and focus/lifecycle control (`NSWorkspace`).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gary_types::{AppInfo, AppsSnapshot, InstalledApp, Pid};
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};
use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType};
use objc2_core_graphics::{CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID};
use objc2_foundation::NSString;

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

fn to_app_info(app: &NSRunningApplication) -> AppInfo {
    let bundle = app.bundleIdentifier().map(|s| s.to_string());
    let name = app
        .localizedName()
        .map(|s| s.to_string())
        .or_else(|| bundle.clone())
        .unwrap_or_else(|| "Unknown".to_owned());
    let path = app
        .bundleURL()
        .and_then(|u| u.path())
        .map(|s| s.to_string());
    AppInfo {
        app: bundle,
        name,
        pid: app.processIdentifier(),
        path,
        active: app.isActive(),
        hidden: app.isHidden(),
    }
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

fn bundle_id_for_app_path(app_path: &Path) -> Option<String> {
    let plist_path = app_path.join("Contents/Info.plist");
    let ns_path = NSString::from_str(&plist_path.to_string_lossy());
    let url = objc2_foundation::NSURL::fileURLWithPath(&ns_path);
    // SAFETY: Standard Foundation plist read into an immutable NSDictionary<NSString, AnyObject>.
    let dict = unsafe {
        objc2_foundation::NSDictionary::<NSString, objc2::runtime::AnyObject>::dictionaryWithContentsOfURL_error(&url)
    }
    .ok()?;
    let key = NSString::from_str("CFBundleIdentifier");
    let val = dict.objectForKey(&key)?;
    let ns_str = val.downcast_ref::<NSString>()?;
    Some(ns_str.to_string())
}

fn collect_bundles(path: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if path.extension().and_then(|e| e.to_str()) == Some("app") {
        if path.exists() {
            out.push(path.to_path_buf());
        }
        return;
    }
    if depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        collect_bundles(&entry.path(), depth - 1, out);
    }
}

/// Enumerates all regular/running macOS applications and the active frontmost app.
#[must_use]
pub fn apps_snapshot() -> AppsSnapshot {
    let ws = NSWorkspace::sharedWorkspace();
    let frontmost = ws.frontmostApplication().map(|a| to_app_info(&a));
    let running = ws
        .runningApplications()
        .iter()
        .map(|a| to_app_info(&a))
        .collect();
    AppsSnapshot { frontmost, running }
}

/// Scans standard macOS application folders up to depth 2 (`/Applications`, `/System/Applications`,
/// `/System/Library/CoreServices/Applications`, `Finder.app`, `~/Applications`).
#[must_use]
pub fn installed_apps() -> Vec<InstalledApp> {
    let mut roots = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Library/CoreServices/Applications"),
        PathBuf::from("/System/Library/CoreServices/Finder.app"),
    ];
    #[expect(
        clippy::disallowed_methods,
        reason = "macOS application directory lookup reads HOME at the OS adapter layer"
    )]
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join("Applications"));
    }

    let mut bundles = Vec::new();
    for root in roots {
        collect_bundles(&root, 2, &mut bundles);
    }

    let mut seen_ids = BTreeSet::new();
    let mut seen_paths = BTreeSet::new();
    let mut out = Vec::new();
    for path in bundles {
        let path_str = path.display().to_string();
        if !seen_paths.insert(path_str.clone()) {
            continue;
        }
        let bundle_id = bundle_id_for_app_path(&path);
        if let Some(ref id) = bundle_id
            && !seen_ids.insert(id.to_ascii_lowercase())
        {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("App")
            .to_owned();
        out.push(InstalledApp {
            name,
            path: path_str,
            app: bundle_id,
        });
    }
    out.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    out
}

fn open_app_dock_style(target: &str) -> Result<AppInfo, String> {
    let ws = NSWorkspace::sharedWorkspace();
    let mut cmd = Command::new("/usr/bin/open");
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let resolved_path: Option<String>;
    let resolved_bundle: Option<String>;

    if is_path_target(target) {
        let expanded = expand_tilde(target);
        if !expanded.exists() {
            return Err(format!("no app at {}", expanded.display()));
        }
        resolved_bundle = bundle_id_for_app_path(&expanded);
        resolved_path = Some(expanded.display().to_string());
        cmd.arg(&expanded);
    } else if is_bundle_id_target(target) {
        let ns_id = NSString::from_str(target);
        let Some(url) = ws.URLForApplicationWithBundleIdentifier(&ns_id) else {
            return Err(format!("no app with bundle id {target}"));
        };
        resolved_bundle = Some(target.to_owned());
        if let Some(path) = url.path() {
            let p = path.to_string();
            cmd.arg(&p);
            resolved_path = Some(p);
        } else {
            cmd.arg("-b").arg(target);
            resolved_path = None;
        }
    } else {
        resolved_bundle = None;
        resolved_path = None;
        cmd.arg("-a").arg(target);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to open {target}: {e}"))?;
    drop(
        std::thread::Builder::new()
            .name("gary-open-reap".to_owned())
            .spawn(move || {
                drop(child.wait());
            }),
    );

    Ok(AppInfo {
        app: resolved_bundle,
        name: target.to_owned(),
        pid: 0,
        path: resolved_path,
        active: true,
        hidden: false,
    })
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

/// Launches an application by bundle ID, `.app` path (expanding `~/`), or display name.
pub fn launch_app(target: &str) -> Result<AppInfo, String> {
    open_app_dock_style(target)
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

/// Activates an application with minimal latency and Dock-click reopen semantics:
/// - If already frontmost with a visible window, leaves it alone and returns its info.
/// - If running and hidden or has an on-screen window, unhides and activates in-process via AppKit.
/// - If running with all windows closed/minimized, or not running, opens via Dock reopen
///   without blocking the event loop.
pub fn activate_app(target: &str) -> Result<AppInfo, String> {
    if let Some(app) = find_running_app(target) {
        let pid = app.processIdentifier();
        if app.isHidden() || has_onscreen_window(pid) {
            if !app.isActive() {
                if app.isHidden() {
                    let _ = app.unhide();
                }
                #[allow(deprecated)]
                let _ = app
                    .activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps);
            }
            let mut info = to_app_info(&app);
            info.active = true;
            info.hidden = false;
            return Ok(info);
        }
    }
    open_app_dock_style(target)
}

/// Requests polite termination of every running application matching `target`.
#[must_use]
pub fn quit_app(target: &str) -> usize {
    let ws = NSWorkspace::sharedWorkspace();
    let canonical_target = is_path_target(target).then(|| canonical_path(&expand_tilde(target)));
    let mut count = 0usize;
    for app in ws.runningApplications().iter() {
        if !app.isTerminated()
            && matches_app(&app, target, canonical_target.as_deref())
            && app.terminate()
        {
            count += 1;
        }
    }
    count
}

/// Restores focus to a previously active process by PID.
pub fn restore_app_focus(pid: Pid) -> bool {
    let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid.get()) else {
        return false;
    };
    #[allow(deprecated)]
    app.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps)
}
