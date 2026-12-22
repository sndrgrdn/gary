//! Bounded on-disk thumbnail/backdrop cache (`~/Library/Caches/gary/theme-thumbs/`).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Maximum cached thumbnail files kept under `~/Library/Caches/gary/theme-thumbs/`.
pub const MAX_THUMB_FILES: usize = 1024;

fn cache_dir() -> Option<PathBuf> {
    #[expect(
        clippy::disallowed_methods,
        reason = "macOS thumbnail cache resolves HOME at the OS adapter layer"
    )]
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/Caches/gary/theme-thumbs"))
}

fn fnv1a_update(mut hash: u64, bytes: &[u8]) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

pub(crate) fn thumb_cache_filename(
    src_path: &str,
    mtime_secs: u64,
    mtime_nanos: u32,
    file_len: u64,
    max_side_px: u32,
    ext: &str,
) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    hash = fnv1a_update(hash, src_path.as_bytes());
    hash = fnv1a_update(hash, b"\0");
    hash = fnv1a_update(hash, &mtime_secs.to_le_bytes());
    hash = fnv1a_update(hash, &mtime_nanos.to_le_bytes());
    hash = fnv1a_update(hash, &file_len.to_le_bytes());
    hash = fnv1a_update(hash, &max_side_px.to_le_bytes());
    hash = fnv1a_update(hash, ext.as_bytes());
    format!("{hash:016x}-{max_side_px}.{ext}")
}

/// Selects filenames to evict (oldest mtime first, deterministic name tie-break) so at most
/// `max_files` entries remain.
pub(crate) fn select_evictions(entries: &[(String, u64)], max_files: usize) -> Vec<String> {
    if entries.len() <= max_files {
        return Vec::new();
    }
    let mut sorted: Vec<(&str, u64)> = entries.iter().map(|(n, t)| (n.as_str(), *t)).collect();
    sorted.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(b.0)));
    sorted
        .into_iter()
        .take(entries.len() - max_files)
        .map(|(n, _)| n.to_owned())
        .collect()
}

fn prune_thumb_cache(dir: &Path, max_files: usize) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<(String, u64)> = Vec::new();
    for entry in read_dir.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        entries.push((name, mtime));
    }
    for victim in select_evictions(&entries, max_files) {
        drop(fs::remove_file(dir.join(victim)));
    }
}

/// Resolves or creates a cached downscaled thumbnail for `src` under
/// `~/Library/Caches/gary/theme-thumbs/`, pruning oldest files beyond [`MAX_THUMB_FILES`].
#[must_use]
pub fn cached_thumbnail_path(
    src: &Path,
    max_side_px: u32,
    jpeg_quality: Option<f32>,
) -> Option<PathBuf> {
    let meta = fs::metadata(src).ok()?;
    if !meta.is_file() {
        return None;
    }
    let dir = cache_dir()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    let (secs, nanos) = modified.map_or((0, 0), |d| (d.as_secs(), d.subsec_nanos()));
    let ext = if jpeg_quality.is_some() { "jpg" } else { "png" };
    let fname = thumb_cache_filename(
        &src.to_string_lossy(),
        secs,
        nanos,
        meta.len(),
        max_side_px,
        ext,
    );
    let dest = dir.join(fname);
    if fs::metadata(&dest).is_ok_and(|m| m.is_file() && m.len() > 0) {
        return Some(dest);
    }
    if !crate::imageio::write_thumbnail_file(src, &dest, max_side_px, jpeg_quality) {
        return None;
    }
    prune_thumb_cache(&dir, MAX_THUMB_FILES);
    Some(dest)
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::{select_evictions, thumb_cache_filename};

    #[tear_pbt::test]
    fn select_evictions_caps_deterministically_oldest_first() {
        property(
            gens::tuple((
                gens::vec(gens::u64_range(1..=100), 0..=32),
                gens::usize_range(0..=16),
            )),
            |_cx, (times, cap)| {
                let entries: Vec<(String, u64)> = times
                    .iter()
                    .enumerate()
                    .map(|(i, t)| (format!("f-{i:02}.png"), *t))
                    .collect();
                let evicted = select_evictions(&entries, cap);
                let expected = entries.len().saturating_sub(cap);
                prop_assert_eq!(evicted.len(), expected);
                let max_evicted = evicted
                    .iter()
                    .filter_map(|n| entries.iter().find(|(e, _)| e == n).map(|(_, t)| *t))
                    .max();
                let min_kept = entries
                    .iter()
                    .filter(|(n, _)| !evicted.contains(n))
                    .map(|(_, t)| *t)
                    .min();
                if let (Some(me), Some(mk)) = (max_evicted, min_kept) {
                    prop_assert!(me <= mk);
                }
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn thumb_cache_filename_invalidates_on_stamp_or_size_change() {
        property(
            gens::tuple((gens::u64_range(1..=1_000_000), gens::u32_range(64..=2048))),
            |_cx, (len, side)| {
                let a = thumb_cache_filename("/a/b.png", 10, 5, len, side, "png");
                let b = thumb_cache_filename("/a/b.png", 10, 5, len, side, "png");
                let c = thumb_cache_filename("/a/b.png", 11, 5, len, side, "png");
                let d = thumb_cache_filename("/a/b.png", 10, 5, len.saturating_add(1), side, "png");
                prop_assert_eq!(&a, &b);
                prop_assert_ne!(&a, &c);
                prop_assert_ne!(&a, &d);
                prop_assert!(a.ends_with(".png"));
            },
        )
        .check();
    }
}
