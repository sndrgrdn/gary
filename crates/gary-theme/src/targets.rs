//! Pure deterministic renderers and atomic writer for external theme targets (Ghostty, Neovim,
//! macOS appearance).

use std::error::Error;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use gary_types::Rgba;

use crate::catalog::NamedPalette;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Explicit filesystem destinations for external theme sync (zero ambient `$HOME` reads).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExternalTargetPaths {
    /// Destination file for Ghostty theme configuration snippet.
    pub ghostty: Option<PathBuf>,
    /// Destination file for Neovim Lua colorscheme snippet.
    pub neovim: Option<PathBuf>,
}

impl ExternalTargetPaths {
    /// Resolves default external target paths under explicit `home` and `support_dir` roots,
    /// enabling each target only when its parent configuration directory already exists.
    #[must_use]
    pub fn discover_defaults(home: &Path, support_dir: &Path) -> Self {
        let support_current = support_dir.join("theme").join("current");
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

        Self { ghostty, neovim }
    }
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

struct HexTokens {
    bg: String,
    fg: String,
    accent: String,
    surface: String,
    good: String,
    warn: String,
    bad: String,
    muted: String,
}

impl HexTokens {
    fn from_palette(palette: &NamedPalette) -> Self {
        Self {
            bg: palette
                .color_or("background", Rgba::from_u8(0x16, 0x16, 0x1e, 0xff))
                .to_hex(),
            fg: palette
                .color_or("foreground", Rgba::from_u8(0xe5, 0xe9, 0xf0, 0xff))
                .to_hex(),
            accent: palette
                .color_or("accent", Rgba::from_u8(0x7a, 0xa2, 0xf7, 0xff))
                .to_hex(),
            surface: palette
                .color_or("surface", Rgba::from_u8(0x1f, 0x23, 0x35, 0xff))
                .to_hex(),
            good: palette
                .color_or("good", Rgba::from_u8(0x9e, 0xce, 0x6a, 0xff))
                .to_hex(),
            warn: palette
                .color_or("warn", Rgba::from_u8(0xe0, 0xaf, 0x68, 0xff))
                .to_hex(),
            bad: palette
                .color_or("bad", Rgba::from_u8(0xf7, 0x76, 0x8e, 0xff))
                .to_hex(),
            muted: palette
                .color_or("muted", Rgba::from_u8(0x56, 0x5f, 0x89, 0xff))
                .to_hex(),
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

/// Renders a deterministic Ghostty theme snippet for `palette`.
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
selection-background = {surface}\n\
selection-foreground = {fg}\n\
palette = 0={surface}\n\
palette = 1={bad}\n\
palette = 2={good}\n\
palette = 3={warn}\n\
palette = 4={accent}\n\
palette = 5={accent}\n\
palette = 6={good}\n\
palette = 7={fg}\n\
palette = 8={muted}\n",
        name = comment_name,
        id = comment_id,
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
    writes
}

/// Atomically writes `content` to `path` by staging a sibling temporary file in the same
/// directory and renaming it into place.
pub fn write_file_atomic(path: &Path, content: &str) -> Result<(), TargetSyncError> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| TargetSyncError::MissingParent(path.to_path_buf()))?;
    fs::create_dir_all(parent).map_err(|source| TargetSyncError::Io {
        path: parent.to_path_buf(),
        source,
    })?;

    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("target");
    let tmp_path = parent.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|source| TargetSyncError::Io {
            path: tmp_path.clone(),
            source,
        })?;

    let write_res = (|| -> Result<(), std::io::Error> {
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(source) = write_res {
        drop(file);
        drop(fs::remove_file(&tmp_path));
        return Err(TargetSyncError::Io {
            path: tmp_path,
            source,
        });
    }
    drop(file);

    fs::rename(&tmp_path, path).map_err(|source| {
        drop(fs::remove_file(&tmp_path));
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

/// Dedicated background worker syncing external theme configs (and optional macOS reload hooks)
/// off the Rune UI thread.
pub struct TargetSyncWorker {
    tx: Option<mpsc::Sender<NamedPalette>>,
    thread: Option<JoinHandle<()>>,
}

impl TargetSyncWorker {
    /// Spawns the background sync thread for `paths`.
    ///
    /// When `run_system_hooks` is `true`, writing a Ghostty target signals `pkill -USR2 -x ghostty`
    /// and committing a palette synchronizes macOS Light/Dark appearance via [`macos_dark_mode`].
    pub fn spawn(
        paths: ExternalTargetPaths,
        run_system_hooks: bool,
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
                    let mut ghostty_written = false;
                    for write in &writes {
                        match write_file_atomic(&write.path, &write.content) {
                            Ok(()) => {
                                if paths.ghostty.as_ref() == Some(&write.path) {
                                    ghostty_written = true;
                                }
                            }
                            Err(err) => {
                                eprintln!("gary-theme: external target sync error: {err}");
                            }
                        }
                    }
                    if run_system_hooks {
                        if ghostty_written {
                            signal_ghostty_reload();
                        }
                        set_macos_dark_mode(macos_dark_mode(&palette));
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
