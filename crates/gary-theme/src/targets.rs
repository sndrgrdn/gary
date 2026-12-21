//! Pure deterministic renderers and atomic writer for external theme targets (Ghostty, Neovim,
//! Rex, wallpaper state, Helium, and macOS appearance).

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use gary_types::Rgba;
use serde::{Deserialize, Serialize};

use crate::catalog::NamedPalette;

/// Privileged Helium theme helper path installed by `sndrgrdn.theme helium setup`.
pub const HELIUM_HELPER_PATH: &str = "/Library/PrivilegedHelperTools/com.sndrgrdn.gary.helium";
/// Sudoers drop-in enabling passwordless invocation of [`HELIUM_HELPER_PATH`].
pub const HELIUM_SUDOERS_PATH: &str = "/etc/sudoers.d/gary-helium";
const HELIUM_BUNDLE_ID: &str = "net.imput.helium";
const REX_APP_SUBPATH: &str = "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex";

/// Callback invoked with the selected wallpaper path when committing a theme with backgrounds.
pub type WallpaperHook = Arc<dyn Fn(PathBuf) + Send + Sync>;

/// Explicit filesystem destinations for external theme sync (zero ambient `$HOME` reads).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExternalTargetPaths {
    /// Destination file for Ghostty theme configuration snippet.
    pub ghostty: Option<PathBuf>,
    /// Destination file for Neovim Lua colorscheme snippet.
    pub neovim: Option<PathBuf>,
    /// Directory where Rex theme import files (`Omarchy <name>`) are staged.
    pub rex_dir: Option<PathBuf>,
    /// Path to the `rex` CLI binary used for live theme import.
    pub rex_bin: Option<PathBuf>,
    /// Path for the one-time `com.superlogical.rex` plist backup.
    pub rex_backup: Option<PathBuf>,
    /// Path to `theme/state.json` remembering the active theme and per-theme wallpaper index.
    pub state_path: Option<PathBuf>,
    /// Path to the privileged Helium helper executable.
    pub helium_helper: Option<PathBuf>,
}

impl ExternalTargetPaths {
    /// Resolves default external target paths under explicit `home` and `support_dir` roots,
    /// enabling each target only when its parent configuration directory already exists.
    #[must_use]
    pub fn discover_defaults(home: &Path, support_dir: &Path) -> Self {
        let theme_root = support_dir.join("theme");
        let support_current = theme_root.join("current");
        let ghostty_dir = home.join(".config").join("ghostty");
        let ghostty = if support_current.is_dir() {
            Some(support_current.join("ghostty.conf"))
        } else if ghostty_dir.is_dir() {
            Some(ghostty_dir.join("themes").join("gary"))
        } else {
            None
        };

        let nvim_dir = home.join(".config").join("nvim");
        let neovim = if support_current.is_dir() {
            Some(support_current.join("neovim.lua"))
        } else if nvim_dir.is_dir() {
            Some(nvim_dir.join("lua").join("gary-theme.lua"))
        } else {
            None
        };

        let rex_bin = find_rex_bin(home);
        let has_rex_stage = rex_bin.is_some() || theme_root.is_dir();
        let rex_dir = has_rex_stage.then(|| theme_root.join("rex"));
        let rex_backup = has_rex_stage.then(|| {
            theme_root
                .join("backups")
                .join("com.superlogical.rex.plist")
        });
        let state_path = theme_root.is_dir().then(|| theme_root.join("state.json"));

        Self {
            ghostty,
            neovim,
            rex_dir,
            rex_bin,
            rex_backup,
            state_path,
            helium_helper: None,
        }
    }

    /// Probes system-wide helper paths (Helium privileged helper and system-installed `rex`)
    /// when running with real OS hooks enabled.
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

/// Persisted background-cycling state compatible with `theme/state.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ThemeBackgroundState {
    #[serde(default)]
    pub backgrounds: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
}

/// Advances or recalls the wallpaper index for `palette` inside `state`.
///
/// Re-applying the already-active theme cycles to the next wallpaper; switching to a different
/// theme restores the last remembered index (clamped to the theme's background list).
#[must_use]
pub fn select_background_for_theme(
    state: &mut ThemeBackgroundState,
    palette: &NamedPalette,
) -> Option<PathBuf> {
    let count = palette.backgrounds.len();
    if count == 0 {
        state.theme = Some(palette.id.clone());
        return None;
    }
    let remembered = state.backgrounds.get(&palette.id).copied();
    let index = if state.theme.as_deref() == Some(palette.id.as_str()) {
        remembered.map_or(0, |prev| (prev + 1) % count)
    } else {
        remembered.unwrap_or(0).min(count - 1)
    };
    state.backgrounds.insert(palette.id.clone(), index);
    state.theme = Some(palette.id.clone());
    palette.backgrounds.get(index).cloned()
}

/// One deterministic file write produced by [`render_target_writes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetWrite {
    /// Target file path to replace atomically.
    pub path: PathBuf,
    /// Complete UTF-8 file contents.
    pub content: String,
}

/// Error returned when atomically writing an external target file fails.
#[derive(Debug)]
pub enum TargetSyncError {
    /// Target path had no parent directory for staging its sibling temp file.
    MissingParent(PathBuf),
    /// Underlying filesystem I/O error.
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl fmt::Display for TargetSyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingParent(path) => {
                write!(f, "target path {} has no parent directory", path.display())
            }
            Self::Io { path, source } => {
                write!(f, "failed to sync target {}: {source}", path.display())
            }
        }
    }
}

impl Error for TargetSyncError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::MissingParent(_) => None,
            Self::Io { source, .. } => Some(source),
        }
    }
}

/// Returns the macOS appearance dark-mode flag for `palette`.
#[must_use]
pub const fn macos_dark_mode(palette: &NamedPalette) -> bool {
    palette.is_dark
}

/// Resolves the lowercase `#rrggbb` color passed to the privileged Helium helper.
#[must_use]
pub fn helium_theme_color(palette: &NamedPalette) -> String {
    if let Some(hex) = palette
        .chromium_theme_color
        .as_deref()
        .filter(|h| is_hex6(h))
    {
        return hex.to_ascii_lowercase();
    }
    if let Some(bg) = palette.palette.get("background") {
        let hex = bg.to_hex().to_ascii_lowercase();
        if is_hex6(&hex) {
            return hex;
        }
    }
    "#1c2027".to_owned()
}

fn is_hex6(raw: &str) -> bool {
    raw.len() == 7 && raw.starts_with('#') && raw.bytes().skip(1).all(|b| b.is_ascii_hexdigit())
}

/// Builds the staged Rex theme file path (`<rex_dir>/Omarchy <sanitized_name>`).
#[must_use]
pub fn rex_theme_file_path(rex_dir: &Path, palette: &NamedPalette) -> PathBuf {
    let sanitized: String = palette
        .name
        .chars()
        .filter(|ch| !ch.is_ascii_control() && *ch != '/' && *ch != '\\')
        .collect();
    let trimmed = sanitized.trim();
    let label = if trimmed.is_empty() { "Gary" } else { trimmed };
    rex_dir.join(format!("Omarchy {label}"))
}

struct HexTokens {
    bg: String,
    fg: String,
    bright_fg: String,
    accent: String,
    surface: String,
    selection: String,
    good: String,
    warn: String,
    bad: String,
    muted: String,
    red: String,
    green: String,
    yellow: String,
    blue: String,
    magenta: String,
    cyan: String,
    bright_red: String,
    bright_green: String,
    bright_yellow: String,
    bright_blue: String,
    bright_magenta: String,
    bright_cyan: String,
}

impl HexTokens {
    fn from_palette(palette: &NamedPalette) -> Self {
        let pick = |keys: &[&str], fallback: Rgba| -> String {
            for key in keys {
                if let Some(color) = palette.palette.get(key) {
                    return color.to_hex();
                }
            }
            fallback.to_hex()
        };
        let bg = palette.color_or("background", Rgba::from_u8(0x16, 0x16, 0x1e, 0xff));
        let fg = palette.color_or("foreground", Rgba::from_u8(0xe5, 0xe9, 0xf0, 0xff));
        let accent = palette.color_or("accent", Rgba::from_u8(0x7a, 0xa2, 0xf7, 0xff));
        let surface = palette.color_or(
            "surface",
            palette.color_or("lighter_background", Rgba::from_u8(0x1f, 0x23, 0x35, 0xff)),
        );
        let good = palette.color_or("good", Rgba::from_u8(0x9e, 0xce, 0x6a, 0xff));
        let warn = palette.color_or("warn", Rgba::from_u8(0xe0, 0xaf, 0x68, 0xff));
        let bad = palette.color_or("bad", Rgba::from_u8(0xf7, 0x76, 0x8e, 0xff));
        let muted = palette.color_or("muted", Rgba::from_u8(0x56, 0x5f, 0x89, 0xff));

        Self {
            bg: bg.to_hex(),
            fg: fg.to_hex(),
            bright_fg: pick(&["bright_foreground", "foreground"], fg),
            accent: accent.to_hex(),
            surface: surface.to_hex(),
            selection: pick(&["selection", "surface", "lighter_background"], surface),
            good: good.to_hex(),
            warn: warn.to_hex(),
            bad: bad.to_hex(),
            muted: muted.to_hex(),
            red: pick(&["red", "bad"], bad),
            green: pick(&["green", "good"], good),
            yellow: pick(&["yellow", "warn"], warn),
            blue: pick(&["blue", "accent"], accent),
            magenta: pick(&["magenta", "accent"], accent),
            cyan: pick(&["cyan", "good"], good),
            bright_red: pick(&["bright_red", "red", "bad"], bad),
            bright_green: pick(&["bright_green", "green", "good"], good),
            bright_yellow: pick(&["bright_yellow", "yellow", "warn"], warn),
            bright_blue: pick(&["bright_blue", "blue", "accent"], accent),
            bright_magenta: pick(&["bright_magenta", "magenta", "accent"], accent),
            bright_cyan: pick(&["bright_cyan", "cyan", "good"], good),
        }
    }
}

fn sanitize_comment_text(input: &str) -> String {
    input.chars().filter(|c| !c.is_ascii_control()).collect()
}

fn escape_lua_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_ascii_control() => {
                out.push_str(&format!("\\{:03}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// Renders a deterministic 16-color Ghostty/Rex theme snippet for `palette`.
#[must_use]
pub fn render_ghostty_theme(palette: &NamedPalette) -> String {
    let c = HexTokens::from_palette(palette);
    let comment_name = sanitize_comment_text(&palette.name);
    let comment_id = sanitize_comment_text(&palette.id);
    format!(
        "# Generated by gary-theme ({name} / {id})\n\
background = {bg}\n\
foreground = {fg}\n\
cursor-color = {accent}\n\
cursor-text = {bg}\n\
selection-background = {selection}\n\
selection-foreground = {fg}\n\
palette = 0={surface}\n\
palette = 1={red}\n\
palette = 2={green}\n\
palette = 3={yellow}\n\
palette = 4={blue}\n\
palette = 5={magenta}\n\
palette = 6={cyan}\n\
palette = 7={fg}\n\
palette = 8={muted}\n\
palette = 9={bright_red}\n\
palette = 10={bright_green}\n\
palette = 11={bright_yellow}\n\
palette = 12={bright_blue}\n\
palette = 13={bright_magenta}\n\
palette = 14={bright_cyan}\n\
palette = 15={bright_fg}\n",
        name = comment_name,
        id = comment_id,
        bg = c.bg,
        fg = c.fg,
        accent = c.accent,
        selection = c.selection,
        surface = c.surface,
        red = c.red,
        green = c.green,
        yellow = c.yellow,
        blue = c.blue,
        magenta = c.magenta,
        cyan = c.cyan,
        muted = c.muted,
        bright_red = c.bright_red,
        bright_green = c.bright_green,
        bright_yellow = c.bright_yellow,
        bright_blue = c.bright_blue,
        bright_magenta = c.bright_magenta,
        bright_cyan = c.bright_cyan,
        bright_fg = c.bright_fg,
    )
}

/// Renders a deterministic Neovim Lua theme snippet for `palette`.
#[must_use]
pub fn render_neovim_lua(palette: &NamedPalette) -> String {
    let c = HexTokens::from_palette(palette);
    let mode = if palette.is_dark { "dark" } else { "light" };
    let comment_name = sanitize_comment_text(&palette.name);
    let escaped_name = escape_lua_string(&palette.name);
    let escaped_id = escape_lua_string(&palette.id);

    format!(
        "-- Generated by gary-theme ({comment_name})\n\
vim.o.background = \"{mode}\"\n\
return {{\n\
  id = \"{id}\",\n\
  name = \"{name}\",\n\
  background = \"{mode}\",\n\
  colors = {{\n\
    bg = \"{bg}\",\n\
    fg = \"{fg}\",\n\
    accent = \"{accent}\",\n\
    surface = \"{surface}\",\n\
    good = \"{good}\",\n\
    warn = \"{warn}\",\n\
    bad = \"{bad}\",\n\
    muted = \"{muted}\",\n\
  }},\n\
}}\n",
        comment_name = comment_name,
        name = escaped_name,
        id = escaped_id,
        bg = c.bg,
        fg = c.fg,
        accent = c.accent,
        surface = c.surface,
        good = c.good,
        warn = c.warn,
        bad = c.bad,
        muted = c.muted,
    )
}

/// Renders all configured external target writes in deterministic order.
#[must_use]
pub fn render_target_writes(
    palette: &NamedPalette,
    paths: &ExternalTargetPaths,
) -> Vec<TargetWrite> {
    let mut writes = Vec::new();
    if let Some(ghostty) = &paths.ghostty {
        writes.push(TargetWrite {
            path: ghostty.clone(),
            content: render_ghostty_theme(palette),
        });
    }
    if let Some(neovim) = &paths.neovim {
        writes.push(TargetWrite {
            path: neovim.clone(),
            content: render_neovim_lua(palette),
        });
    }
    if let Some(rex_dir) = &paths.rex_dir {
        writes.push(TargetWrite {
            path: rex_theme_file_path(rex_dir, palette),
            content: render_ghostty_theme(palette),
        });
    }
    writes
}

/// Atomically writes `content` to `path` by staging a sibling temporary file in the same
/// directory and renaming it into place.
pub fn write_file_atomic(path: &Path, content: &str) -> Result<(), TargetSyncError> {
    let _parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| TargetSyncError::MissingParent(path.to_path_buf()))?;
    gary_config::atomic::write_atomic(path, content.as_bytes()).map_err(|source| {
        TargetSyncError::Io {
            path: path.to_path_buf(),
            source,
        }
    })
}

/// Applies all planned [`TargetWrite`] entries atomically.
pub fn apply_target_writes(writes: &[TargetWrite]) -> Result<(), TargetSyncError> {
    for write in writes {
        write_file_atomic(&write.path, &write.content)?;
    }
    Ok(())
}

fn read_background_state(path: &Path) -> ThemeBackgroundState {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn update_background_state(state_path: Option<&Path>, palette: &NamedPalette) -> Option<PathBuf> {
    let Some(path) = state_path else {
        return palette.backgrounds.first().cloned();
    };
    let mut state = read_background_state(path);
    let chosen = select_background_for_theme(&mut state, palette);
    if let Ok(json) = serde_json::to_string(&state)
        && let Err(err) = write_file_atomic(path, &json)
    {
        eprintln!("gary-theme: failed to persist theme state: {err}");
    }
    chosen
}

#[cfg(target_os = "macos")]
fn signal_ghostty_reload() {
    let status = Command::new("pkill")
        .args(["-USR2", "-x", "ghostty"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if let Err(err) = status {
        eprintln!("gary-theme: failed to signal ghostty reload: {err}");
    }
}

#[cfg(not(target_os = "macos"))]
fn signal_ghostty_reload() {}

#[cfg(target_os = "macos")]
fn current_macos_dark_mode() -> Option<bool> {
    let output = Command::new("defaults")
        .args(["read", "-g", "AppleInterfaceStyle"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if output.status.success() {
        Some(
            String::from_utf8_lossy(&output.stdout)
                .trim()
                .eq_ignore_ascii_case("dark"),
        )
    } else {
        Some(false)
    }
}

#[cfg(target_os = "macos")]
fn set_macos_dark_mode(dark: bool) {
    if current_macos_dark_mode() == Some(dark) {
        return;
    }
    let script = format!(
        "tell application \"System Events\" to tell appearance preferences to set dark mode to {dark}"
    );
    match Command::new("osascript")
        .args(["-e", &script])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(status) if status.success() => {}
        Ok(status) => {
            eprintln!("gary-theme: osascript appearance sync exited with {status}");
        }
        Err(err) => {
            eprintln!("gary-theme: failed to run osascript appearance sync: {err}");
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn set_macos_dark_mode(_dark: bool) {}

#[cfg(target_os = "macos")]
fn run_rex_do(rex_bin: &Path, action: &str, arg: &str, label: &str) {
    if let Err(err) = Command::new(rex_bin)
        .args(["do", action, arg])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        eprintln!("gary-theme: failed to {label}: {err}");
    }
}

#[cfg(target_os = "macos")]
fn sync_rex(rex_bin: &Path, rex_backup: Option<&Path>, theme_file: &Path, dark: bool) {
    if let Some(backup) = rex_backup
        && !backup.exists()
    {
        if let Some(parent) = backup.parent() {
            drop(std::fs::create_dir_all(parent));
        }
        drop(
            Command::new("defaults")
                .args(["export", "com.superlogical.rex"])
                .arg(backup)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status(),
        );
    }
    let mode = if dark { "dark" } else { "light" };
    run_rex_do(
        rex_bin,
        "client.theme.import",
        &format!("path={}", theme_file.display()),
        "import rex theme",
    );
    run_rex_do(
        rex_bin,
        "client.setting.interface.appearance.scheme",
        &format!("value={mode}"),
        "set rex appearance scheme",
    );
}

#[cfg(not(target_os = "macos"))]
fn sync_rex(_rex_bin: &Path, _rex_backup: Option<&Path>, _theme_file: &Path, _dark: bool) {}

#[cfg(target_os = "macos")]
fn set_wallpaper_osascript(path: &Path) {
    match Command::new("osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "tell application \"System Events\" to set picture of every desktop to (item 1 of argv)",
            "-e",
            "end run",
            "--",
        ])
        .arg(path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(status) if status.success() => {}
        Ok(status) => {
            eprintln!("gary-theme: osascript wallpaper sync exited with {status}");
        }
        Err(err) => {
            eprintln!("gary-theme: failed to run osascript wallpaper sync: {err}");
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn set_wallpaper_osascript(_path: &Path) {}

#[cfg(target_os = "macos")]
fn sync_helium(helper: &Path, color_hex: &str) {
    let status = Command::new("/usr/bin/sudo")
        .arg("-n")
        .arg(helper)
        .arg(color_hex)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => {
            eprintln!("gary-theme: helium helper exited with {s}");
            return;
        }
        Err(err) => {
            eprintln!("gary-theme: failed to invoke helium helper: {err}");
            return;
        }
    }
    let jxa = format!(
        "ObjC.import(\"AppKit\");\n\
         ObjC.bindFunction(\"_CFPreferencesManagementStatusChangedForDomains\", [\"void\", [\"id\"]]);\n\
         $._CFPreferencesManagementStatusChangedForDomains($([\"{HELIUM_BUNDLE_ID}\"]));\n\
         var apps = $.NSRunningApplication.runningApplicationsWithBundleIdentifier(\"{HELIUM_BUNDLE_ID}\"), out = [];\n\
         for (var i = 0; i < apps.count; i++) {{ var url = apps.objectAtIndex(i).executableURL; if (!url.isNil()) out.push(url.path.js); }}\n\
         out.join(\"\\n\")"
    );
    let Ok(output) = Command::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", &jxa])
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

/// Dedicated background worker syncing external theme configs (and optional macOS reload hooks)
/// off the Rune UI thread.
pub struct TargetSyncWorker {
    tx: Option<mpsc::Sender<NamedPalette>>,
    thread: Option<JoinHandle<()>>,
}

impl TargetSyncWorker {
    /// Spawns the background sync thread for `paths` without a main-thread wallpaper hook.
    pub fn spawn(
        paths: ExternalTargetPaths,
        run_system_hooks: bool,
    ) -> Result<Self, std::io::Error> {
        Self::spawn_with_wallpaper_hook(paths, run_system_hooks, None)
    }

    /// Spawns the background sync thread for `paths`, routing wallpaper updates through
    /// `on_wallpaper` when provided so AppKit calls stay on the main thread.
    pub fn spawn_with_wallpaper_hook(
        paths: ExternalTargetPaths,
        run_system_hooks: bool,
        on_wallpaper: Option<WallpaperHook>,
    ) -> Result<Self, std::io::Error> {
        let (tx, rx) = mpsc::channel::<NamedPalette>();
        let thread = thread::Builder::new()
            .name("gary-theme-targets".to_owned())
            .spawn(move || {
                while let Ok(mut palette) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        palette = newer;
                    }
                    let writes = render_target_writes(&palette, &paths);
                    let rex_target = paths
                        .rex_dir
                        .as_ref()
                        .map(|dir| rex_theme_file_path(dir, &palette));
                    let mut ghostty_written = false;
                    let mut rex_written = false;
                    for write in &writes {
                        match write_file_atomic(&write.path, &write.content) {
                            Ok(()) => {
                                if paths.ghostty.as_ref() == Some(&write.path) {
                                    ghostty_written = true;
                                }
                                if rex_target.as_ref() == Some(&write.path) {
                                    rex_written = true;
                                }
                            }
                            Err(err) => {
                                eprintln!("gary-theme: external target sync error: {err}");
                            }
                        }
                    }
                    let selected_bg =
                        update_background_state(paths.state_path.as_deref(), &palette);
                    if run_system_hooks {
                        let dark = macos_dark_mode(&palette);
                        if ghostty_written {
                            signal_ghostty_reload();
                        }
                        if rex_written
                            && let (Some(rex_bin), Some(theme_file)) =
                                (paths.rex_bin.as_deref(), rex_target.as_deref())
                        {
                            sync_rex(rex_bin, paths.rex_backup.as_deref(), theme_file, dark);
                        }
                        if let Some(bg_path) = selected_bg {
                            if let Some(hook) = &on_wallpaper {
                                hook(bg_path);
                            } else {
                                set_wallpaper_osascript(&bg_path);
                            }
                        }
                        if let Some(helper) = paths.helium_helper.as_deref() {
                            sync_helium(helper, &helium_theme_color(&palette));
                        }
                        set_macos_dark_mode(dark);
                    }
                }
            })?;
        Ok(Self {
            tx: Some(tx),
            thread: Some(thread),
        })
    }

    /// Queues `palette` for background target synchronization without blocking the caller.
    ///
    /// Returns `false` if the worker thread has stopped.
    #[must_use]
    pub fn submit(&self, palette: NamedPalette) -> bool {
        self.tx.as_ref().is_some_and(|tx| tx.send(palette).is_ok())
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
