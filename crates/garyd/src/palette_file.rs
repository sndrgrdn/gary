//! Symlink-safe atomic `palette.toml` writer that preserves `mode`, comments, and extended tokens.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::AtomicU64;

use gary_config::Theme;
use gary_config::atomic::{resolve_symlink_target, write_atomic};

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
    _seq: &AtomicU64,
) -> std::io::Result<()> {
    let target = resolve_symlink_target(path);
    let existing = std::fs::read_to_string(&target).ok();
    let content = merge_palette_toml(existing.as_deref(), theme);
    write_atomic(&target, content.as_bytes())
}
