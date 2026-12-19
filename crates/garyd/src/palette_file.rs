//! Symlink-safe atomic `palette.toml` writer that preserves `mode`, comments, and extended tokens.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::Theme;

const MAX_SYMLINK_HOPS: usize = 16;

/// Resolves symlinks (including dangling symlinks whose target does not exist yet) so atomic
/// rename updates the symlink target file instead of replacing the symlink itself.
pub(crate) fn resolve_symlink_target(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    for _ in 0..MAX_SYMLINK_HOPS {
        let Ok(meta) = std::fs::symlink_metadata(&current) else {
            break;
        };
        if !meta.file_type().is_symlink() {
            return std::fs::canonicalize(&current).unwrap_or(current);
        }
        let Ok(target) = std::fs::read_link(&current) else {
            break;
        };
        current = if target.is_absolute() {
            target
        } else {
            current
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(target)
        };
    }
    if let Ok(canon) = std::fs::canonicalize(&current) {
        return canon;
    }
    if let (Some(parent), Some(name)) = (current.parent(), current.file_name())
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
    {
        return canon_parent.join(name);
    }
    current
}

fn parse_top_level_assignment(line: &str) -> Option<(String, &str, &str)> {
    let trimmed_start = line.trim_start();
    if trimmed_start.is_empty() || trimmed_start.starts_with('#') || trimmed_start.starts_with('[')
    {
        return None;
    }
    let (key, after_key) = parse_key(trimmed_start)?;
    let ws_before_eq = after_key.trim_start();
    let after_eq_raw = ws_before_eq.strip_prefix('=')?;
    let val_start_ws = after_eq_raw.trim_start();
    let suffix = skip_toml_string_value(val_start_ws)?;
    let value_start_offset = line.len().saturating_sub(val_start_ws.len());
    let prefix = line.get(..value_start_offset)?;
    Some((key, prefix, suffix))
}

fn parse_key(input: &str) -> Option<(String, &str)> {
    if let Some(rest) = input.strip_prefix('"') {
        let end = rest.find('"')?;
        return Some((rest.get(..end)?.to_owned(), rest.get(end + 1..)?));
    }
    if let Some(rest) = input.strip_prefix('\'') {
        let end = rest.find('\'')?;
        return Some((rest.get(..end)?.to_owned(), rest.get(end + 1..)?));
    }
    let end = input
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .unwrap_or(input.len());
    if end == 0 {
        return None;
    }
    Some((input.get(..end)?.to_owned(), input.get(end..)?))
}

fn skip_toml_string_value(input: &str) -> Option<&str> {
    if let Some(rest) = input.strip_prefix('"') {
        let mut escaped = false;
        for (idx, ch) in rest.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '"' {
                return rest.get(idx + 1..);
            }
        }
        return None;
    }
    if let Some(rest) = input.strip_prefix('\'') {
        let end = rest.find('\'')?;
        return rest.get(end + 1..);
    }
    None
}

/// Updates matching top-level color tokens in `existing` while preserving `mode`, comments,
/// blank lines, table sections, and any extended tokens absent from `theme.colors`.
pub(crate) fn merge_palette_toml(existing: Option<&str>, theme: &Theme) -> String {
    let mut written: BTreeSet<String> = BTreeSet::new();
    let mut out = String::new();
    let mut in_table_section = false;
    let mut appended_missing = false;

    if let Some(raw) = existing {
        for line in raw.lines() {
            let trimmed = line.trim_start();
            if !in_table_section && trimmed.starts_with('[') {
                append_missing_tokens(&mut out, theme, &mut written);
                appended_missing = true;
                in_table_section = true;
            }
            if !in_table_section
                && let Some((key, prefix, suffix)) = parse_top_level_assignment(line)
                && key != "mode"
                && gary_types::is_valid_color_token(&key)
                && let Some(color) = theme.colors.get(&key)
            {
                out.push_str(prefix);
                out.push('"');
                out.push_str(&color.to_hex());
                out.push('"');
                out.push_str(suffix);
                out.push('\n');
                written.insert(key);
                continue;
            }
            out.push_str(line);
            out.push('\n');
        }
    }

    if !appended_missing {
        append_missing_tokens(&mut out, theme, &mut written);
    }
    out
}

fn append_missing_tokens(out: &mut String, theme: &Theme, written: &mut BTreeSet<String>) {
    for (name, color) in &theme.colors {
        if name == "mode" || !gary_types::is_valid_color_token(name) || written.contains(name) {
            continue;
        }
        out.push_str(name);
        out.push_str(" = \"");
        out.push_str(&color.to_hex());
        out.push_str("\"\n");
        written.insert(name.clone());
    }
}

/// Atomically merges and writes `theme` into `path`, following symlinks so dotfiles links stay intact.
pub(crate) fn write_palette_atomic(
    path: &Path,
    theme: &Theme,
    seq: &AtomicU64,
) -> std::io::Result<()> {
    let target = resolve_symlink_target(path);
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    if !parent.as_os_str().is_empty() {
        std::fs::create_dir_all(parent)?;
    }
    let existing = std::fs::read_to_string(&target).ok();
    let content = merge_palette_toml(existing.as_deref(), theme);

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("palette.toml");
    let n = seq.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{n}", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)?;
    if let Err(err) = file
        .write_all(content.as_bytes())
        .and_then(|()| file.sync_all())
    {
        drop(file);
        drop(std::fs::remove_file(&tmp_path));
        return Err(err);
    }
    drop(file);
    if let Err(err) = std::fs::rename(&tmp_path, &target) {
        drop(std::fs::remove_file(&tmp_path));
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use std::os::unix::fs::symlink;

    use gary_config::Palette;
    use gary_types::Rgba;

    use super::*;

    #[test]
    fn merge_preserves_mode_comments_and_extended_tokens() {
        let existing = "\
# Theme header
mode = \"light\"
accent = \"#7aa2f7\" # brand blue
cursor = \"#ff00ff\"
extended_token = '#123456'

[meta]
author = \"gary\"
";
        let mut theme = Theme::from_palette(&Palette::default());
        theme
            .colors
            .insert("accent".to_owned(), Rgba::from_u8(0x11, 0x22, 0x33, 0xff));
        theme
            .colors
            .insert("bad key".to_owned(), Rgba::from_u8(1, 2, 3, 255));
        theme
            .colors
            .insert("mode".to_owned(), Rgba::from_u8(0xff, 0x00, 0x00, 0xff));

        let merged = merge_palette_toml(Some(existing), &theme);
        assert!(merged.contains("# Theme header\n"));
        assert!(merged.contains("mode = \"light\"\n"));
        assert!(!merged.contains("mode = \"#ff0000\""));
        assert!(merged.contains("accent = \"#112233\" # brand blue\n"));
        assert!(merged.contains("cursor = \"#ff00ff\"\n"));
        assert!(merged.contains("extended_token = '#123456'\n"));
        assert!(merged.contains("[meta]\nauthor = \"gary\"\n"));
        assert!(!merged.contains("bad key"));

        let top_level = merged.split("[meta]").next().expect("top level");
        let parsed = Palette::parse_toml(top_level).expect("top level parses cleanly");
        assert_eq!(
            parsed.get("accent"),
            Some(Rgba::from_u8(0x11, 0x22, 0x33, 0xff))
        );
        assert_eq!(
            parsed.get("cursor"),
            Some(Rgba::from_u8(0xff, 0x00, 0xff, 0xff))
        );
        assert_eq!(
            parsed.get("extended_token"),
            Some(Rgba::from_u8(0x12, 0x34, 0x56, 0xff))
        );
    }

    #[test]
    fn atomic_write_resolves_symlinks_and_preserves_link() {
        let dir =
            std::env::temp_dir().join(format!("garyd-palette-symlink-test-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&dir));
        let real_dir = dir.join("dotfiles");
        let cfg_dir = dir.join("config");
        std::fs::create_dir_all(&real_dir).expect("mkdir real");
        std::fs::create_dir_all(&cfg_dir).expect("mkdir cfg");

        let real_file = real_dir.join("palette.toml");
        std::fs::write(
            &real_file,
            "mode = \"dark\"\ncustom = \"#abcdef\"\naccent = \"#000000\"\n",
        )
        .expect("write real");
        let link = cfg_dir.join("palette.toml");
        symlink(&real_file, &link).expect("symlink");

        let mut theme = Theme::from_palette(&Palette::default());
        theme
            .colors
            .insert("accent".to_owned(), Rgba::from_u8(0xaa, 0xbb, 0xcc, 0xff));
        let seq = AtomicU64::new(0);
        write_palette_atomic(&link, &theme, &seq).expect("write through symlink");

        assert!(
            std::fs::symlink_metadata(&link)
                .expect("lstat")
                .file_type()
                .is_symlink(),
            "palette.toml symlink must be preserved"
        );
        let updated = std::fs::read_to_string(&real_file).expect("read target");
        assert!(updated.contains("mode = \"dark\"\n"));
        assert!(updated.contains("custom = \"#abcdef\"\n"));
        assert!(updated.contains("accent = \"#aabbcc\"\n"));

        drop(std::fs::remove_dir_all(&dir));
    }
}
