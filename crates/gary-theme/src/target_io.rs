//! Safe JSON/Ghostty config updaters, non-colliding backups, and symlink-safe atomic writes.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::targets::ExternalTargetPaths;

static NEXT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) fn read_json_object(
    path: &Path,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(serde_json::Map::new());
        }
        Err(err) => return Err(format!("read {}: {err}", path.display())),
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(serde_json::Map::new());
    }
    match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(serde_json::Value::Object(map)) => Ok(map),
        Ok(_) => Err(format!(
            "refusing to overwrite {}: root is not a JSON object",
            path.display()
        )),
        Err(err) => Err(format!(
            "refusing to overwrite {} (unparseable/JSONC): {err}",
            path.display()
        )),
    }
}

pub(crate) fn try_update_json_setting(
    path: &Path,
    key: &str,
    value: &str,
) -> Result<String, String> {
    let mut map = read_json_object(path)?;
    map.insert(key.to_owned(), serde_json::Value::String(value.to_owned()));
    serde_json::to_string_pretty(&map)
        .map(|s| s + "\n")
        .map_err(|e| format!("serialize {}: {e}", path.display()))
}

pub(crate) fn try_update_bar_alpha_json(path: &Path, alpha: f64) -> Result<String, String> {
    let mut map = read_json_object(path)?;
    let bar = map
        .entry("bar".to_owned())
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    if let serde_json::Value::Object(bar_map) = bar {
        bar_map.remove("background-alpha");
        bar_map.insert(
            "glassyAlpha".to_owned(),
            serde_json::Value::from(alpha.clamp(0.0, 0.35)),
        );
    } else {
        return Err(format!(
            "refusing to overwrite {}: 'bar' is not a JSON object",
            path.display()
        ));
    }
    serde_json::to_string_pretty(&map)
        .map(|s| s + "\n")
        .map_err(|e| format!("serialize {}: {e}", path.display()))
}

pub(crate) fn update_ghostty_config(path: &Path, conf_path: &Path) -> String {
    let line = format!("theme = \"{}\"", conf_path.display());
    let existing = fs::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<String> = existing.lines().map(str::to_owned).collect();
    let mut replaced = false;
    for entry in &mut lines {
        let is_exact_theme_key = entry
            .trim_start()
            .split_once('=')
            .is_some_and(|(k, _)| k.trim() == "theme");
        if is_exact_theme_key {
            *entry = line.clone();
            replaced = true;
        }
    }
    if !replaced {
        lines.push(line);
    }
    lines.join("\n") + "\n"
}

pub(crate) fn backup_key_for(paths: &ExternalTargetPaths, target: &Path) -> String {
    let mappings: [(&Option<PathBuf>, &str); 9] = [
        (&paths.gary_palette, "gary-palette.toml"),
        (&paths.gary_theme_json, "gary-theme.json"),
        (&paths.ghostty_conf, "ghostty.conf"),
        (&paths.ghostty_config, "ghostty-config"),
        (&paths.cursor_settings, "cursor-settings.json"),
        (&paths.pi_theme, "pi-gary-system.json"),
        (&paths.pi_settings, "pi-settings.json"),
        (&paths.superego_theme, "superego-gary.json"),
        (&paths.superego_settings, "superego-app-settings.json"),
    ];
    for (slot, key) in mappings {
        if slot.as_deref() == Some(target) {
            return key.to_owned();
        }
    }
    let mut sanitized = String::new();
    for ch in target.to_string_lossy().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            sanitized.push(ch);
        } else {
            sanitized.push('_');
        }
    }
    let tail_start = sanitized.len().saturating_sub(64);
    sanitized[tail_start..].to_owned()
}

pub(crate) fn backup_once(backups_dir: Option<&Path>, key: &str, target: &Path) {
    let Some(dir) = backups_dir else {
        return;
    };
    if !target.is_file() {
        return;
    }
    let dest = dir.join(key);
    if dest.exists() {
        return;
    }
    if fs::create_dir_all(dir).is_ok() {
        drop(fs::copy(target, dest));
    }
}

/// Atomically writes `content` to `path` via a unique sibling temp file opened with
/// `O_NOFOLLOW | O_NONBLOCK`.
pub fn write_file_atomic(path: &Path, content: &str) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("target");
    let seq = NEXT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!("{file_name}.gary.{}.{seq}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&tmp)?;
    let write_res = file
        .write_all(content.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = write_res {
        drop(fs::remove_file(&tmp));
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, path) {
        drop(fs::remove_file(&tmp));
        return Err(err);
    }
    Ok(())
}
