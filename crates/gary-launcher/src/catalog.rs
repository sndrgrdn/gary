//! Deterministic `.app` bundle scanner with `Info.plist` metadata extraction.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_SCAN_DEPTH: usize = 2;
const BPLIST_MAGIC: &[u8] = b"bplist";

/// One launchable macOS application discovered in an application directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    /// Stable unique identifier for the application (normalized bundle path).
    pub id: String,
    /// Display name derived from `CFBundleDisplayName`, `CFBundleName`, or the `.app` stem.
    pub name: String,
    /// Pre-lowercased display name for allocation-free ranking and sorting.
    pub name_lower: String,
    /// macOS bundle identifier (`CFBundleIdentifier`) from `Contents/Info.plist`, if present.
    pub bundle_id: Option<String>,
    /// Path to the `.app` bundle on disk.
    pub path: PathBuf,
    /// Pre-lowercased search keywords derived from the name, stem, and enclosing folder.
    pub keywords_lower: Vec<String>,
}

impl AppEntry {
    /// Constructs an [`AppEntry`] with pre-lowercased name and keywords.
    #[must_use]
    pub fn new(
        name: String,
        path: PathBuf,
        bundle_id: Option<String>,
        keywords: Vec<String>,
    ) -> Self {
        let id = path.to_string_lossy().into_owned();
        let name_lower = name.to_lowercase();
        let keywords_lower = keywords
            .into_iter()
            .map(|kw| kw.to_lowercase())
            .filter(|kw| !kw.is_empty())
            .collect();
        Self {
            id,
            name,
            name_lower,
            bundle_id: bundle_id
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty()),
            path,
            keywords_lower,
        }
    }
}

/// Extracted display metadata from a bundle's `Contents/Info.plist`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlistMetadata {
    /// `CFBundleIdentifier`, when present and non-empty.
    pub bundle_id: Option<String>,
    /// `CFBundleDisplayName` (falling back to `CFBundleName`), when present and resolved.
    pub display_name: Option<String>,
}

/// Parses top-level `CFBundleIdentifier`, `CFBundleDisplayName`, and `CFBundleName` string
/// entries from an XML plist document without descending into nested `<dict>` elements.
#[must_use]
pub fn parse_info_plist_xml(xml: &str) -> PlistMetadata {
    let mut bundle_id = None;
    let mut display_name = None;
    let mut bundle_name = None;
    let mut dict_depth: usize = 0;
    let mut pending_key: Option<String> = None;
    let mut rest = xml;

    while let Some(open) = rest.find('<') {
        rest = &rest[open + 1..];
        if let Some(after_comment) = rest.strip_prefix("!--") {
            let Some(end) = after_comment.find("-->") else {
                break;
            };
            rest = &after_comment[end + 3..];
            continue;
        }
        if rest.starts_with('?') || rest.starts_with('!') {
            let Some(end) = rest.find('>') else {
                break;
            };
            rest = &rest[end + 1..];
            continue;
        }

        let Some(close) = rest.find('>') else {
            break;
        };
        let raw_tag = rest[..close].trim();
        rest = &rest[close + 1..];

        let self_closing = raw_tag.ends_with('/');
        let tag_body = raw_tag.strip_suffix('/').unwrap_or(raw_tag).trim();
        let tag_name = tag_body.split_whitespace().next().unwrap_or("");

        match tag_name {
            "dict" => {
                if !self_closing {
                    dict_depth += 1;
                }
                pending_key = None;
            }
            "/dict" => {
                dict_depth = dict_depth.saturating_sub(1);
                pending_key = None;
            }
            "key" if dict_depth == 1 && !self_closing => {
                let Some((content, after)) = read_element_text(rest, "</key>") else {
                    break;
                };
                rest = after;
                let decoded = unescape_xml(content.trim());
                pending_key = if matches!(
                    decoded.as_str(),
                    "CFBundleIdentifier" | "CFBundleDisplayName" | "CFBundleName"
                ) {
                    Some(decoded)
                } else {
                    None
                };
            }
            "string" if dict_depth == 1 && !self_closing => {
                let Some((content, after)) = read_element_text(rest, "</string>") else {
                    break;
                };
                rest = after;
                if let Some(key) = pending_key.take() {
                    let decoded = unescape_xml(content.trim());
                    if let Some(value) = sanitize_plist_value(&decoded) {
                        match key.as_str() {
                            "CFBundleIdentifier" if bundle_id.is_none() => {
                                bundle_id = Some(value);
                            }
                            "CFBundleDisplayName" if display_name.is_none() => {
                                display_name = Some(value);
                            }
                            "CFBundleName" if bundle_name.is_none() => {
                                bundle_name = Some(value);
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {
                if dict_depth == 1 {
                    pending_key = None;
                }
            }
        }
    }

    PlistMetadata {
        bundle_id,
        display_name: display_name.or(bundle_name),
    }
}

fn read_element_text<'a>(input: &'a str, close_tag: &str) -> Option<(&'a str, &'a str)> {
    let idx = input.find(close_tag)?;
    Some((&input[..idx], &input[idx + close_tag.len()..]))
}

fn sanitize_plist_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if (trimmed.starts_with("$(") && trimmed.ends_with(')'))
        || (trimmed.starts_with("${") && trimmed.ends_with('}'))
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn unescape_xml(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after_amp = &rest[amp + 1..];
        if let Some(semi) = after_amp.find(';') {
            let entity = &after_amp[..semi];
            match entity {
                "amp" => out.push('&'),
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" => out.push('\''),
                _ => {
                    if let Some(hex) = entity
                        .strip_prefix("#x")
                        .or_else(|| entity.strip_prefix("#X"))
                        && let Ok(code) = u32::from_str_radix(hex, 16)
                        && let Some(ch) = char::from_u32(code)
                    {
                        out.push(ch);
                    } else if let Some(dec) = entity.strip_prefix('#')
                        && let Ok(code) = dec.parse::<u32>()
                        && let Some(ch) = char::from_u32(code)
                    {
                        out.push(ch);
                    } else {
                        out.push('&');
                        out.push_str(entity);
                        out.push(';');
                    }
                }
            }
            rest = &after_amp[semi + 1..];
        } else {
            out.push('&');
            rest = after_amp;
        }
    }
    out.push_str(rest);
    out
}

fn read_bundle_metadata(bundle_path: &Path) -> PlistMetadata {
    let plist_path = bundle_path.join("Contents").join("Info.plist");
    let Ok(bytes) = fs::read(&plist_path) else {
        return PlistMetadata::default();
    };
    if bytes.starts_with(BPLIST_MAGIC) {
        let Ok(output) = Command::new("/usr/bin/plutil")
            .args(["-convert", "xml1", "-o", "-"])
            .arg(&plist_path)
            .output()
        else {
            return PlistMetadata::default();
        };
        if !output.status.success() {
            return PlistMetadata::default();
        }
        return std::str::from_utf8(&output.stdout)
            .map_or_else(|_| PlistMetadata::default(), parse_info_plist_xml);
    }
    let text = String::from_utf8_lossy(&bytes);
    parse_info_plist_xml(&text)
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
        a.name_lower
            .cmp(&b.name_lower)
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
            if !path.is_dir() || out.contains_key(&path) {
                continue;
            }
            let Some(stem) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let meta = read_bundle_metadata(&path);
            let name = meta.display_name.unwrap_or_else(|| stem.to_owned());
            let extra_stem = (name != stem).then_some(stem);
            let keywords = derive_keywords(&name, extra_stem, folder_keyword);
            out.insert(
                path.clone(),
                AppEntry::new(name, path, meta.bundle_id, keywords),
            );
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

fn derive_keywords(name: &str, stem: Option<&str>, folder_keyword: Option<&str>) -> Vec<String> {
    let mut set = BTreeSet::new();
    for source in std::iter::once(name).chain(stem).chain(folder_keyword) {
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
