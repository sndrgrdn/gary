#![allow(unsafe_code)]

//! Running/installed macOS application enumeration and focus/lifecycle control (`NSWorkspace`).

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use gary_types::{AppInfo, AppsSnapshot, InstalledApp, Pid};
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};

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

/// Scans standard macOS application folders (`/Applications`, `/System/Applications`, `~/Applications`).
#[must_use]
pub fn installed_apps() -> Vec<InstalledApp> {
    let mut dirs = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
    ];
    #[expect(
        clippy::disallowed_methods,
        reason = "macOS application directory lookup reads HOME at the OS adapter layer"
    )]
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join("Applications"));
    }

    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("app") {
                continue;
            }
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("App")
                .to_owned();
            out.push(InstalledApp {
                name,
                path: path.display().to_string(),
                app: None,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.path.cmp(&b.path)));
    out
}

/// Launches an application by bundle ID, path, or display name via `/usr/bin/open`.
pub fn launch_app(target: &str) -> Result<AppInfo, String> {
    let mut cmd = Command::new("/usr/bin/open");
    if target.contains('.') && !target.ends_with(".app") && !target.contains('/') {
        cmd.arg("-b").arg(target);
    } else if target.ends_with(".app") || target.contains('/') {
        cmd.arg(target);
    } else {
        cmd.arg("-a").arg(target);
    }
    let status = cmd
        .status()
        .map_err(|e| format!("failed to launch {target}: {e}"))?;
    if !status.success() {
        return Err(format!("open exited with {status} for {target}"));
    }
    Ok(AppInfo {
        app: target.contains('.').then(|| target.to_owned()),
        name: target.to_owned(),
        pid: 0,
        path: None,
        active: true,
        hidden: false,
    })
}

/// Activates a running application matching `target` by bundle ID or name.
pub fn activate_app(target: &str) -> Result<AppInfo, String> {
    let ws = NSWorkspace::sharedWorkspace();
    let needle = target.to_ascii_lowercase();
    for app in ws.runningApplications().iter() {
        let info = to_app_info(&app);
        let matches_bundle = info
            .app
            .as_deref()
            .is_some_and(|b| b.eq_ignore_ascii_case(&needle));
        let matches_name = info.name.eq_ignore_ascii_case(&needle);
        if matches_bundle || matches_name {
            #[allow(deprecated)]
            let _ =
                app.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps);
            return Ok(info);
        }
    }
    Err(format!("running app not found: {target}"))
}

/// Requests polite termination of every running application matching `target`.
#[must_use]
pub fn quit_app(target: &str) -> usize {
    let ws = NSWorkspace::sharedWorkspace();
    let needle = target.to_ascii_lowercase();
    let mut count = 0usize;
    for app in ws.runningApplications().iter() {
        let info = to_app_info(&app);
        let matches_bundle = info
            .app
            .as_deref()
            .is_some_and(|b| b.eq_ignore_ascii_case(&needle));
        let matches_name = info.name.eq_ignore_ascii_case(&needle);
        if (matches_bundle || matches_name) && app.terminate() {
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
