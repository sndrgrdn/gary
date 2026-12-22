//! Retina `2880x1800` PNG decode regression check, pre-warm plan, and display-name suffix check.

use std::collections::BTreeSet;

use gary_theme::{
    BACKDROP_CACHE_CAP, BACKDROP_MAX_SIDE, FLANKING_PREVIEW_MAX_SIDE, NamedPalette,
    PREVIEW_MAX_SIDE, display_name_from_stem, prewarm_plan, theme_backdrop_limits,
    theme_flanking_preview_limits, theme_preview_limits, visible_slots,
};
use tear_host::Failure;

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &byte in data {
        s1 = (s1 + u32::from(byte)) % 65_521;
        s2 = (s2 + s1) % 65_521;
    }
    (s2 << 16) | s1
}

fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(body);
    let mut crc_buf = Vec::with_capacity(4 + body.len());
    crc_buf.extend_from_slice(tag);
    crc_buf.extend_from_slice(body);
    out.extend_from_slice(&crc32(&crc_buf).to_be_bytes());
}

fn encode_solid_rgb_png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let row_bytes = 1 + (w as usize) * 3;
    let mut raw = vec![0u8; row_bytes * (h as usize)];
    for row in raw.chunks_exact_mut(row_bytes) {
        row[0] = 0;
        for px in row[1..].as_chunks_mut::<3>().0 {
            px.copy_from_slice(&rgb);
        }
    }
    let mut zlib = Vec::with_capacity(raw.len() + (raw.len() / 65_535 + 2) * 5 + 6);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let chunks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (idx, chunk) in chunks.iter().enumerate() {
        let is_last = u8::from(idx + 1 == chunks.len());
        let len = chunk.len() as u16;
        zlib.push(is_last);
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"IDAT", &zlib);
    push_png_chunk(&mut png, b"IEND", &[]);
    png
}

pub(super) fn check_prewarm_plan(catalog: &[NamedPalette]) -> Result<(), Failure> {
    let radius = 5;
    for active_idx in [0usize, 4.min(catalog.len().saturating_sub(1))] {
        let active_id = &catalog[active_idx].id;
        let (previews, backdrops) = prewarm_plan(catalog, active_id, radius);
        let expected_slots = visible_slots(catalog.len(), active_idx, radius);
        let expected_ids: BTreeSet<&str> = expected_slots
            .iter()
            .filter(|s| s.relative.abs() < radius)
            .filter_map(|s| catalog.get(s.match_index).map(|p| p.id.as_str()))
            .collect();
        let got_previews: BTreeSet<&str> = previews.iter().map(String::as_str).collect();
        if previews.first().map(String::as_str) != Some(active_id.as_str()) {
            return Err(Failure::assert(
                "prewarm-active-not-first",
                format!("expected active {active_id} first in previews, got {previews:?}"),
            ));
        }
        if got_previews.len() != previews.len() || got_previews != expected_ids {
            return Err(Failure::assert(
                "prewarm-preview-window-mismatch",
                format!(
                    "expected unique visible window (|rel|<radius) {expected_ids:?}, got {previews:?}"
                ),
            ));
        }
        if BACKDROP_CACHE_CAP != 2
            || PREVIEW_MAX_SIDE != 1024
            || FLANKING_PREVIEW_MAX_SIDE != 512
            || BACKDROP_MAX_SIDE != 1536
        {
            return Err(Failure::assert(
                "theme-cache-budgets-drift",
                format!(
                    "expected cap=2 preview=1024 flanking=512 backdrop=1536, got {BACKDROP_CACHE_CAP}/{PREVIEW_MAX_SIDE}/{FLANKING_PREVIEW_MAX_SIDE}/{BACKDROP_MAX_SIDE}"
                ),
            ));
        }
        let expected_bd: BTreeSet<&str> = [active_id.as_str()].into_iter().collect();
        let got_bd: BTreeSet<&str> = backdrops.iter().map(String::as_str).collect();
        if got_bd != expected_bd {
            return Err(Failure::assert(
                "prewarm-backdrop-window-mismatch",
                format!("expected active backdrop only {expected_bd:?}, got {backdrops:?}"),
            ));
        }
    }
    let flanking = theme_flanking_preview_limits();
    if flanking.max_side() != FLANKING_PREVIEW_MAX_SIDE || flanking.mips() || !flanking.gpu_only() {
        return Err(Failure::assert(
            "flanking-limits-flags",
            format!("expected flanking max_side=512 mips=false gpu_only=true, got {flanking:?}"),
        ));
    }
    Ok(())
}

pub(super) fn check_retina_preview_decode() -> Result<(), Failure> {
    let limits = theme_preview_limits();
    if limits.mips() || !limits.gpu_only() {
        return Err(Failure::assert(
            "preview-limits-flags",
            format!("expected mips=false gpu_only=true, got {limits:?}"),
        ));
    }
    let png = encode_solid_rgb_png(2880, 1800, [48, 128, 196]);
    let tmp =
        std::env::temp_dir().join(format!("gary-tear-preview-file-{}.png", std::process::id()));
    std::fs::write(&tmp, &png).map_err(|e| Failure::assert("preview-tmp-write", e.to_string()))?;
    let cache = rune::ImageCache::new(std::sync::Arc::new(|| {}));
    let target_px = (768.0_f32 * 2.0).min(PREVIEW_MAX_SIDE as f32);
    let img = cache.file_scaled_with_limits(&tmp, target_px, 1.0, limits);
    let waited = img.wait();
    drop(std::fs::remove_file(&tmp));
    let [w, h] =
        waited.map_err(|e| Failure::assert("retina-preview-decode-failed", format!("{e:?}")))?;
    if w == 0 || h == 0 || w > PREVIEW_MAX_SIDE || h > PREVIEW_MAX_SIDE {
        return Err(Failure::assert(
            "retina-preview-bad-dimensions",
            format!("expected scaled 2880x1800 preview in 1..={PREVIEW_MAX_SIDE}, got {w}x{h}"),
        ));
    }
    Ok(())
}

pub(super) fn check_backdrop_decode() -> Result<(), Failure> {
    let limits = theme_backdrop_limits();
    if limits.mips() || !limits.gpu_only() {
        return Err(Failure::assert(
            "backdrop-limits-flags",
            format!("expected mips=false gpu_only=true, got {limits:?}"),
        ));
    }
    if limits.max_side() != BACKDROP_MAX_SIDE
        || limits.max_source_side() < 6144
        || limits.max_source_pixels() < 6144 * 3456
        || limits.max_source_alloc() < 6144 * 3456 * 4
    {
        return Err(Failure::assert(
            "backdrop-limits-too-small",
            format!("theme_backdrop_limits() must accept 6144x3456 sources: {limits:?}"),
        ));
    }
    let png = encode_solid_rgb_png(3072, 1728, [30, 90, 170]);
    let cache = rune::ImageCache::new(std::sync::Arc::new(|| {}));
    let target_px = (1728.0_f32 * 2.0).min(BACKDROP_MAX_SIDE as f32);
    let img = cache.load_scaled_with_limits(png, target_px, 1.0, limits);
    let [w, h] = img
        .wait()
        .map_err(|e| Failure::assert("backdrop-decode-failed", format!("{e:?}")))?;
    if w == 0 || h == 0 || w > BACKDROP_MAX_SIDE || h > BACKDROP_MAX_SIDE {
        return Err(Failure::assert(
            "backdrop-bad-dimensions",
            format!("expected scaled 3072x1728 backdrop in 1..={BACKDROP_MAX_SIDE}, got {w}x{h}"),
        ));
    }
    Ok(())
}

pub(super) fn check_display_names() -> Result<(), Failure> {
    for (stem, want) in [
        ("kanagawa-dragon-v2", "Kanagawa Dragon"),
        ("kanagawa-lotus-v2", "Kanagawa Lotus"),
        ("nord-v2", "Nord"),
        ("amber-console-v3", "Amber Console"),
        ("v2", "V2"),
    ] {
        let got = display_name_from_stem(stem);
        if got != want {
            return Err(Failure::assert(
                "display-name-suffix",
                format!("display_name_from_stem({stem:?}) = {got:?}, expected {want:?}"),
            ));
        }
    }
    Ok(())
}
