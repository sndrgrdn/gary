//! Deterministic `.app` bundle scanner with explicit directory inputs.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const MAX_SCAN_DEPTH: usize = 2;

/// One launchable macOS application discovered in an application directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    /// Stable unique identifier for the application (normalized bundle path).
    pub id: String,
    /// Display name derived from the `.app` bundle stem.
    pub name: String,
    /// Path to the `.app` bundle on disk.
    pub path: PathBuf,
    /// Normalized search keywords derived from the bundle name and enclosing folder.
    pub keywords: Vec<String>,
}

/// Scans `dirs` for `.app` bundles and returns a deterministically sorted, deduplicated catalog.
///
/// Recurses into plain subdirectories up to two levels deep (e.g. `Utilities/Terminal.app`)
/// without descending into `.app` bundles themselves. Unreadable directories are skipped cleanly.
#[must_use]
pub fn scan_app_dirs(dirs: &[PathBuf]) -> Vec<AppEntry> {
    let mut by_path: BTreeMap<PathBuf, AppEntry> = BTreeMap::new();
    for dir in dirs {
        scan_dir_recursive(dir, None, 0, &mut by_path);
    }

    let mut entries: Vec<AppEntry> = by_path.into_values().collect();
    entries.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.path.cmp(&b.path))
    });
    entries
}

fn scan_dir_recursive(
    dir: &Path,
    folder_keyword: Option<&str>,
    depth: usize,
    out: &mut BTreeMap<PathBuf, AppEntry>,
) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };

    let mut children: Vec<PathBuf> = read_dir
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    children.sort();

    for path in children {
        let is_app = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));

        if is_app {
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::trim)
                .filter(|stem| !stem.is_empty())
                .map(str::to_owned)
            else {
                continue;
            };
            let id = path.to_string_lossy().into_owned();
            let keywords = derive_keywords(&name, folder_keyword);
            out.entry(path.clone()).or_insert_with(|| AppEntry {
                id,
                name,
                path,
                keywords,
            });
            continue;
        }

        if depth < MAX_SCAN_DEPTH && path.is_dir() {
            let is_symlink = fs::symlink_metadata(&path)
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(true);
            if !is_symlink {
                let next_keyword = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|n| !n.starts_with('.'));
                scan_dir_recursive(&path, next_keyword, depth + 1, out);
            }
        }
    }
}

fn derive_keywords(name: &str, folder_keyword: Option<&str>) -> Vec<String> {
    let mut set = BTreeSet::new();
    for source in std::iter::once(name).chain(folder_keyword) {
        for token in split_tokens(source) {
            let lower = token.to_lowercase();
            if !lower.is_empty() {
                set.insert(lower);
            }
        }
    }
    set.into_iter().collect()
}

fn split_tokens(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut prev_lower = false;

    for ch in input.chars() {
        if !ch.is_alphanumeric() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            prev_lower = false;
            continue;
        }
        if prev_lower && ch.is_uppercase() && !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
        current.push(ch);
        prev_lower = ch.is_lowercase();
    }

    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}
