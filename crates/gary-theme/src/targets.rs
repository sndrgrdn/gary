//! Atomic target writer and background sync worker for the approved Gary target set:
//! Gary, Wallpaper, macOS appearance, Rex, Helium, Ghostty, Cursor, pi, and Superego.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use crate::catalog::{NamedPalette, ThemeMode, load_theme_state, save_theme_state};
pub use crate::target_io::write_file_atomic;
use crate::target_io::{
    backup_key_for, backup_once, read_json_object, try_update_bar_alpha_json,
    try_update_json_setting, update_ghostty_config,
};
use crate::target_templates::{
    render_cursor_theme_json, render_gary_palette_toml, render_ghostty_conf, render_pi_json,
    render_superego_json,
};

/// Privileged Helium theme helper path.
pub const HELIUM_HELPER_PATH: &str = "/Library/PrivilegedHelperTools/com.sndrgrdn.gary.helium";
/// Sudoers drop-in path enabling passwordless Helium updates.
pub const HELIUM_SUDOERS_PATH: &str = "/etc/sudoers.d/gary-helium";
const HELIUM_BUNDLE_ID: &str = "net.imput.helium";
const REX_APP_SUBPATH: &str = "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex";

/// Callback invoked with the selected wallpaper path so AppKit calls stay on the main thread.
pub type WallpaperHook = Arc<dyn Fn(PathBuf) + Send + Sync>;

/// One planned atomic file write emitted by [`try_render_target_writes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetWrite {
    pub path: PathBuf,
    pub content: String,
}

/// Explicit destinations for the approved Gary theme sync targets (zero ambient `$HOME` reads).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExternalTargetPaths {
    pub gary_palette: Option<PathBuf>,
    pub gary_theme_json: Option<PathBuf>,
    pub ghostty_conf: Option<PathBuf>,
    pub ghostty_config: Option<PathBuf>,
    pub cursor_ext_dir: Option<PathBuf>,
    pub cursor_settings: Option<PathBuf>,
    pub pi_theme: Option<PathBuf>,
    pub pi_settings: Option<PathBuf>,
    pub superego_theme: Option<PathBuf>,
    pub superego_settings: Option<PathBuf>,
    pub rex_dir: Option<PathBuf>,
    pub rex_bin: Option<PathBuf>,
    pub rex_backup: Option<PathBuf>,
    pub backups_dir: Option<PathBuf>,
    pub state_path: Option<PathBuf>,
    pub helium_helper: Option<PathBuf>,
}

impl ExternalTargetPaths {
    /// Discovers installed target destinations strictly under `home` and `support_dir`.
    #[must_use]
    pub fn discover_defaults(home: &Path, support_dir: &Path) -> Self {
        let theme_root = support_dir.join("theme");
        let current = theme_root.join("current");
        let backups_dir = Some(theme_root.join("backups"));

        let gary_dir = home.join(".config").join("gary");
        let gary_palette = gary_dir.is_dir().then(|| gary_dir.join("palette.toml"));
        let gary_theme_json = gary_dir.is_dir().then(|| gary_dir.join("theme.json"));

        let ghostty_dir = home.join(".config").join("ghostty");
        let ghostty_app_dir = home
            .join("Library")
            .join("Application Support")
            .join("com.mitchellh.ghostty");
        let ghostty_present = ghostty_dir.is_dir()
            || ghostty_app_dir.is_dir()
            || Path::new("/Applications/Ghostty.app").exists();
        let ghostty_conf = ghostty_present.then(|| current.join("ghostty.conf"));
        let ghostty_config = ghostty_present.then(|| {
            [
                ghostty_dir.join("config.ghostty"),
                ghostty_dir.join("config"),
                ghostty_app_dir.join("config.ghostty"),
                ghostty_app_dir.join("config"),
            ]
            .into_iter()
            .find(|p| p.is_file())
            .unwrap_or_else(|| ghostty_dir.join("config"))
        });

        let cursor_ext_root = home.join(".cursor").join("extensions");
        let cursor_user_dir = home
            .join("Library")
            .join("Application Support")
            .join("Cursor")
            .join("User");
        let cursor_present = cursor_user_dir.is_dir();
        let cursor_ext_dir = cursor_present.then(|| cursor_ext_root.join("gary-theme"));
        let cursor_settings = cursor_present.then(|| cursor_user_dir.join("settings.json"));

        let pi_dir = home.join(".pi").join("agent");
        let pi_theme = pi_dir
            .is_dir()
            .then(|| pi_dir.join("themes").join("gary-system.json"));
        let pi_settings = pi_dir.is_dir().then(|| pi_dir.join("settings.json"));

        let superego_dir = home.join(".superego");
        let superego_theme = superego_dir
            .is_dir()
            .then(|| superego_dir.join("themes").join("gary.json"));
        let superego_settings = superego_dir
            .is_dir()
            .then(|| superego_dir.join("app-settings.json"));

        let rex_bin = find_rex_bin(home);
        let rex_present = rex_bin.is_some() || theme_root.is_dir();
        let rex_dir = rex_present.then(|| theme_root.join("rex"));
        let rex_backup = rex_present.then(|| {
            theme_root
                .join("backups")
                .join("com.superlogical.rex.plist")
        });

        Self {
            gary_palette,
            gary_theme_json,
            ghostty_conf,
            ghostty_config,
            cursor_ext_dir,
            cursor_settings,
            pi_theme,
            pi_settings,
            superego_theme,
            superego_settings,
            rex_dir,
            rex_bin,
            rex_backup,
            backups_dir,
            state_path: Some(theme_root.join("state.json")),
            helium_helper: None,
        }
    }

    /// Probes system-installed `rex` and Helium helper paths when system hooks are enabled.
    #[must_use]
    pub fn with_system_targets(mut self) -> Self {
        if self.rex_bin.is_none() {
            self.rex_bin = [
                PathBuf::from("/opt/homebrew/bin/rex"),
                PathBuf::from("/usr/local/bin/rex"),
            ]
            .into_iter()
            .find(|p| p.is_file());
        }
        if self.helium_helper.is_none() {
            let helper = Path::new(HELIUM_HELPER_PATH);
            let sudoers = Path::new(HELIUM_SUDOERS_PATH);
            if helper.is_file() && sudoers.exists() {
                self.helium_helper = Some(helper.to_path_buf());
            }
        }
        self
    }
}

fn find_rex_bin(home: &Path) -> Option<PathBuf> {
    [home.join(REX_APP_SUBPATH), home.join(".local/bin/rex")]
        .into_iter()
        .find(|p| p.is_file())
}

/// Returns the Rex theme file path (`Gary <Name>`).
#[must_use]
pub fn rex_theme_file_path(dir: &Path, palette: &NamedPalette) -> PathBuf {
    dir.join(format!("Gary {}", palette.name))
}

/// Renders all planned atomic file writes for `palette`, returning `(writes, skipped_errors)`.
/// Existing JSON/JSONC files that fail to parse as JSON objects are skipped rather than overwritten.
#[must_use]
pub fn try_render_target_writes(
    palette: &NamedPalette,
    paths: &ExternalTargetPaths,
) -> (Vec<TargetWrite>, Vec<String>) {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    let ghostty_conf_str = render_ghostty_conf(palette);

    if let Some(p) = &paths.gary_palette {
        out.push(TargetWrite {
            path: p.clone(),
            content: render_gary_palette_toml(palette),
        });
    }
    if let Some(p) = &paths.gary_theme_json
        && let Some(alpha) = palette.bar_alpha
    {
        match try_update_bar_alpha_json(p, alpha) {
            Ok(content) => out.push(TargetWrite {
                path: p.clone(),
                content,
            }),
            Err(err) => errors.push(err),
        }
    }
    if let Some(p) = &paths.ghostty_conf {
        out.push(TargetWrite {
            path: p.clone(),
            content: ghostty_conf_str.clone(),
        });
        if let Some(cfg) = &paths.ghostty_config {
            out.push(TargetWrite {
                path: cfg.clone(),
                content: update_ghostty_config(cfg, p),
            });
        }
    }
    if let Some(dir) = &paths.rex_dir {
        out.push(TargetWrite {
            path: rex_theme_file_path(dir, palette),
            content: ghostty_conf_str,
        });
    }
    if let Some(ext_dir) = &paths.cursor_ext_dir {
        let theme_json = render_cursor_theme_json(palette);
        let ui_theme = match palette.mode {
            ThemeMode::Light => "vs",
            ThemeMode::Dark => "vs-dark",
        };
        let manifest = serde_json::json!({
            "name": "gary-theme",
            "displayName": "Gary",
            "description": "Gary color theme",
            "publisher": "local",
            "version": "1.0.0",
            "engines": { "vscode": "^1.70.0" },
            "categories": ["Themes"],
            "contributes": {
                "themes": [{
                    "label": "Gary",
                    "uiTheme": ui_theme,
                    "path": "./themes/gary-color-theme.json",
                    "_watch": true,
                }]
            }
        });
        out.push(TargetWrite {
            path: ext_dir.join("themes").join("gary-color-theme.json"),
            content: theme_json,
        });
        out.push(TargetWrite {
            path: ext_dir.join("package.json"),
            content: serde_json::to_string_pretty(&manifest).unwrap_or_default() + "\n",
        });
    }
    if let Some(settings) = &paths.cursor_settings {
        let pref_key = match palette.mode {
            ThemeMode::Dark => "workbench.preferredDarkColorTheme",
            ThemeMode::Light => "workbench.preferredLightColorTheme",
        };
        match read_json_object(settings) {
            Ok(mut map) => {
                map.insert(
                    pref_key.to_owned(),
                    serde_json::Value::String("Gary".to_owned()),
                );
                map.insert(
                    "workbench.colorTheme".to_owned(),
                    serde_json::Value::String("Gary".to_owned()),
                );
                if let Ok(serialized) = serde_json::to_string_pretty(&map) {
                    out.push(TargetWrite {
                        path: settings.clone(),
                        content: serialized + "\n",
                    });
                }
            }
            Err(err) => errors.push(err),
        }
    }
    if let Some(p) = &paths.pi_theme {
        out.push(TargetWrite {
            path: p.clone(),
            content: render_pi_json(palette),
        });
    }
    if let Some(p) = &paths.pi_settings {
        match try_update_json_setting(p, "theme", "gary-system") {
            Ok(content) => out.push(TargetWrite {
                path: p.clone(),
                content,
            }),
            Err(err) => errors.push(err),
        }
    }
    if let Some(p) = &paths.superego_theme {
        out.push(TargetWrite {
            path: p.clone(),
            content: render_superego_json(palette),
        });
    }
    if let Some(p) = &paths.superego_settings {
        match try_update_json_setting(p, "app.theme", "gary") {
            Ok(content) => out.push(TargetWrite {
                path: p.clone(),
                content,
            }),
            Err(err) => errors.push(err),
        }
    }
    (out, errors)
}

fn update_wallpaper_state(
    state_path: Option<&Path>,
    palette: &NamedPalette,
    advance: bool,
) -> Option<PathBuf> {
    let mut state = state_path.map(load_theme_state).unwrap_or_default();
    state.theme = Some(palette.id.clone());
    let bg_len = palette.backgrounds.len();
    let next_idx = if bg_len == 0 {
        0
    } else if advance {
        let cur = state.backgrounds.get(&palette.id).copied().unwrap_or(0);
        (cur + 1) % bg_len
    } else {
        state.backgrounds.get(&palette.id).copied().unwrap_or(0) % bg_len
    };
    if bg_len > 0 {
        state.backgrounds.insert(palette.id.clone(), next_idx);
    }
    if let Some(path) = state_path {
        drop(save_theme_state(path, &state));
    }
    palette.background_at(next_idx).map(Path::to_path_buf)
}

fn helium_theme_color(palette: &NamedPalette) -> &str {
    palette
        .browser_color
        .as_deref()
        .or_else(|| palette.hex("background"))
        .unwrap_or("#1c2027")
}

#[cfg(target_os = "macos")]
fn set_macos_dark_mode(dark: bool) {
    let script = format!(
        "tell application \"System Events\" to tell appearance preferences to set dark mode to {dark}"
    );
    drop(
        Command::new("/usr/bin/osascript")
            .args(["-e", &script])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    );
}

#[cfg(not(target_os = "macos"))]
fn set_macos_dark_mode(_dark: bool) {}

#[cfg(target_os = "macos")]
fn signal_ghostty_reload() {
    drop(
        Command::new("/usr/bin/pkill")
            .args(["-USR2", "-x", "ghostty"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    );
}

#[cfg(not(target_os = "macos"))]
fn signal_ghostty_reload() {}

#[cfg(target_os = "macos")]
fn sync_rex(rex_bin: &Path, backup: Option<&Path>, theme_file: &Path, dark: bool) {
    if let Some(backup_path) = backup
        && !backup_path.exists()
    {
        if let Some(parent) = backup_path.parent() {
            drop(fs::create_dir_all(parent));
        }
        drop(
            Command::new("/usr/bin/defaults")
                .args(["export", "com.superlogical.rex"])
                .arg(backup_path)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status(),
        );
    }
    let path_arg = format!("path={}", theme_file.display());
    drop(
        Command::new(rex_bin)
            .args(["do", "client.theme.import", &path_arg])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    );
    let scheme = if dark { "dark" } else { "light" };
    let val_arg = format!("value={scheme}");
    drop(
        Command::new(rex_bin)
            .args(["do", "client.setting.interface.appearance.scheme", &val_arg])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    );
}

#[cfg(not(target_os = "macos"))]
fn sync_rex(_rex_bin: &Path, _backup: Option<&Path>, _theme_file: &Path, _dark: bool) {}

#[cfg(target_os = "macos")]
fn sync_helium(helper: &Path, color_hex: &str) {
    drop(
        Command::new("/usr/bin/sudo")
            .args(["-n"])
            .arg(helper)
            .arg(color_hex)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    );
    let script = format!(
        "ObjC.import(\"AppKit\"); \
         ObjC.bindFunction(\"_CFPreferencesManagementStatusChangedForDomains\", [\"void\", [\"id\"]]); \
         $._CFPreferencesManagementStatusChangedForDomains($([\"{HELIUM_BUNDLE_ID}\"])); \
         var apps = $.NSRunningApplication.runningApplicationsWithBundleIdentifier(\"{HELIUM_BUNDLE_ID}\"); \
         var out = []; \
         for (var i = 0; i < apps.count; i++) {{ var u = apps.objectAtIndex(i).executableURL; if (!u.isNil()) out.push(u.path.js); }} \
         out.join(\"\\n\")"
    );
    let Ok(output) = Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", &script])
        .output()
    else {
        return;
    };
    if !output.status.success() {
        return;
    }
    for exe in String::from_utf8_lossy(&output.stdout).lines() {
        let exe = exe.trim();
        if !exe.is_empty() {
            drop(
                Command::new(exe)
                    .args(["--refresh-platform-policy", "--no-startup-window"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status(),
            );
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn sync_helium(_helper: &Path, _color_hex: &str) {}

enum SyncJob {
    ApplyTheme(NamedPalette),
    NextWallpaper(NamedPalette),
}

/// Off-main-thread worker applying theme file writes and approved system hooks.
pub struct TargetSyncWorker {
    tx: Option<mpsc::Sender<SyncJob>>,
    thread: Option<JoinHandle<()>>,
}

impl TargetSyncWorker {
    /// Spawns the sync worker thread for `paths`.
    pub fn spawn(
        paths: ExternalTargetPaths,
        run_system_hooks: bool,
        on_wallpaper: Option<WallpaperHook>,
    ) -> Result<Self, std::io::Error> {
        let (tx, rx) = mpsc::channel::<SyncJob>();
        let thread = thread::Builder::new()
            .name("gary-theme-targets".to_owned())
            .spawn(move || {
                while let Ok(mut job) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        job = newer;
                    }
                    match job {
                        SyncJob::ApplyTheme(palette) => {
                            let (writes, skip_errors) = try_render_target_writes(&palette, &paths);
                            for err in skip_errors {
                                eprintln!("gary-theme: skipped target write: {err}");
                            }
                            let rex_target = paths
                                .rex_dir
                                .as_ref()
                                .map(|d| rex_theme_file_path(d, &palette));
                            let mut ghostty_written = false;
                            let mut rex_written = false;
                            for write in &writes {
                                let bkey = backup_key_for(&paths, &write.path);
                                backup_once(paths.backups_dir.as_deref(), &bkey, &write.path);
                                match write_file_atomic(&write.path, &write.content) {
                                    Ok(()) => {
                                        if paths.ghostty_conf.as_ref() == Some(&write.path) {
                                            ghostty_written = true;
                                        }
                                        if rex_target.as_ref() == Some(&write.path) {
                                            rex_written = true;
                                        }
                                    }
                                    Err(err) => {
                                        eprintln!(
                                            "gary-theme: target write {}: {err}",
                                            write.path.display()
                                        );
                                    }
                                }
                            }
                            let bg = update_wallpaper_state(
                                paths.state_path.as_deref(),
                                &palette,
                                false,
                            );
                            if run_system_hooks {
                                let dark = palette.mode == ThemeMode::Dark;
                                if ghostty_written {
                                    signal_ghostty_reload();
                                }
                                if rex_written
                                    && let (Some(bin), Some(file)) =
                                        (paths.rex_bin.as_deref(), rex_target.as_deref())
                                {
                                    sync_rex(bin, paths.rex_backup.as_deref(), file, dark);
                                }
                                if let Some(path) = bg
                                    && let Some(hook) = &on_wallpaper
                                {
                                    hook(path);
                                }
                                if let Some(helper) = paths.helium_helper.as_deref() {
                                    sync_helium(helper, helium_theme_color(&palette));
                                }
                                set_macos_dark_mode(dark);
                            }
                        }
                        SyncJob::NextWallpaper(palette) => {
                            let bg =
                                update_wallpaper_state(paths.state_path.as_deref(), &palette, true);
                            if run_system_hooks
                                && let Some(path) = bg
                                && let Some(hook) = &on_wallpaper
                            {
                                hook(path);
                            }
                        }
                    }
                }
            })?;
        Ok(Self {
            tx: Some(tx),
            thread: Some(thread),
        })
    }

    /// Queues a full theme sync without blocking the UI thread.
    #[must_use]
    pub fn submit_theme(&self, palette: NamedPalette) -> bool {
        self.tx
            .as_ref()
            .is_some_and(|tx| tx.send(SyncJob::ApplyTheme(palette)).is_ok())
    }

    /// Queues advancing the active theme's wallpaper index without blocking the UI thread.
    #[must_use]
    pub fn submit_next_wallpaper(&self, palette: NamedPalette) -> bool {
        self.tx
            .as_ref()
            .is_some_and(|tx| tx.send(SyncJob::NextWallpaper(palette)).is_ok())
    }
}

impl Drop for TargetSyncWorker {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
    }
}
