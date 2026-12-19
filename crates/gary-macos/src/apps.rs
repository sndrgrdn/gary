#![allow(unsafe_code)]

//! Running/installed macOS application enumeration and focus/lifecycle control (`NSWorkspace`).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gary_types::{AppInfo, AppsSnapshot, InstalledApp, Pid};
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};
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

fn matches_running(info: &AppInfo, target: &str, canonical_target: Option<&Path>) -> bool {
    if let Some(target_path) = canonical_target {
        return info
            .path
            .as_deref()
            .is_some_and(|p| canonical_path(Path::new(p)) == target_path);
    }
    let needle = target.to_ascii_lowercase();
    let matches_bundle = info
        .app
        .as_deref()
        .is_some_and(|b| b.eq_ignore_ascii_case(&needle));
    let matches_name = info.name.eq_ignore_ascii_case(&needle);
    matches_bundle || matches_name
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

    let status = cmd
        .status()
        .map_err(|e| format!("failed to open {target}: {e}"))?;
    if !status.success() {
        return Err(format!("open exited with {status} for {target}"));
    }

    Ok(AppInfo {
        app: resolved_bundle,
        name: target.to_owned(),
        pid: 0,
        path: resolved_path,
        active: true,
        hidden: false,
    })
}

/// Launches an application by bundle ID, `.app` path (expanding `~/`), or display name.
pub fn launch_app(target: &str) -> Result<AppInfo, String> {
    open_app_dock_style(target)
}

/// Activates an application the way the Dock does:
/// - If already frontmost, leaves it alone and returns its info.
/// - If running behind other windows, brings it to the front (even from a background hotkey).
/// - If not running, launches it.
pub fn activate_app(target: &str) -> Result<AppInfo, String> {
    let ws = NSWorkspace::sharedWorkspace();
    let canonical_target = is_path_target(target).then(|| canonical_path(&expand_tilde(target)));
    for app in ws.runningApplications().iter() {
        let info = to_app_info(&app);
        if info.active && matches_running(&info, target, canonical_target.as_deref()) {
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
        let info = to_app_info(&app);
        if matches_running(&info, target, canonical_target.as_deref()) && app.terminate() {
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
