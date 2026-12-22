//! Pure RGBA8 preview/photo transforms: mirror, flip, rotate, and zoom crop.

use gary_types::{CameraResolution, InvariantViolation, ensure};
use serde::{Deserialize, Serialize};

pub const MIN_ZOOM_PCT: u16 = 100;
pub const MAX_ZOOM_PCT: u16 = 300;

/// Non-destructive framing guide drawn over the live Camera preview.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CameraOverlayGuide {
    #[default]
    Off,
    Thirds,
    Center,
}

impl CameraOverlayGuide {
    /// All framing guide modes in menu order.
    pub const ALL: [Self; 3] = [Self::Off, Self::Thirds, Self::Center];

    /// Short display label for the guide selector.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Thirds => "Thirds",
            Self::Center => "Center",
        }
    }

    /// Cycles through `Off -> Thirds -> Center -> Off`.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Thirds,
            Self::Thirds => Self::Center,
            Self::Center => Self::Off,
        }
    }
}

/// Clockwise rotation applied to both preview frames and captured photos.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CameraRotation {
    #[default]
    Deg0,
    Deg90,
    Deg180,
    Deg270,
}

impl CameraRotation {
    /// All rotation steps in menu order.
    pub const ALL: [Self; 4] = [Self::Deg0, Self::Deg90, Self::Deg180, Self::Deg270];

    /// Short degree label for the rotation button.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Deg0 => "0°",
            Self::Deg90 => "90°",
            Self::Deg180 => "180°",
            Self::Deg270 => "270°",
        }
    }

    /// Rotates 90 degrees clockwise.
    #[must_use]
    pub const fn next_cw(self) -> Self {
        match self {
            Self::Deg0 => Self::Deg90,
            Self::Deg90 => Self::Deg180,
            Self::Deg180 => Self::Deg270,
            Self::Deg270 => Self::Deg0,
        }
    }

    #[must_use]
    pub const fn swaps_axes(self) -> bool {
        matches!(self, Self::Deg90 | Self::Deg270)
    }
}

/// Combined Gary Camera preview/photo adjustments and capture resolution preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CameraAdjustments {
    pub mirrored: bool,
    pub flip_vertical: bool,
    pub rotation: CameraRotation,
    pub zoom_pct: u16,
    pub guide: CameraOverlayGuide,
    pub resolution: CameraResolution,
}

impl Default for CameraAdjustments {
    fn default() -> Self {
        Self {
            mirrored: true,
            flip_vertical: false,
            rotation: CameraRotation::Deg0,
            zoom_pct: MIN_ZOOM_PCT,
            guide: CameraOverlayGuide::Off,
            resolution: CameraResolution::Hd720,
        }
    }
}

impl CameraAdjustments {
    /// Returns `true` when every preview/photo look adjustment is neutral.
    #[must_use]
    pub const fn is_default_look(&self) -> bool {
        !self.flip_vertical
            && matches!(self.rotation, CameraRotation::Deg0)
            && self.zoom_pct == MIN_ZOOM_PCT
            && matches!(self.guide, CameraOverlayGuide::Off)
    }

    /// Resets flip, rotation, zoom, and framing guide to neutral values.
    pub fn reset_look(&mut self) {
        self.flip_vertical = false;
        self.rotation = CameraRotation::Deg0;
        self.zoom_pct = MIN_ZOOM_PCT;
        self.guide = CameraOverlayGuide::Off;
    }

    /// Clamps persisted fields into valid ranges.
    pub fn sanitize(&mut self) {
        self.zoom_pct = self.zoom_pct.clamp(MIN_ZOOM_PCT, MAX_ZOOM_PCT);
    }

    /// Validates numeric adjustment ranges.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            (MIN_ZOOM_PCT..=MAX_ZOOM_PCT).contains(&self.zoom_pct),
            "CameraAdjustments",
            || {
                format!(
                    "zoom_pct {} out of {MIN_ZOOM_PCT}..={MAX_ZOOM_PCT}",
                    self.zoom_pct
                )
            },
        )?;
        Ok(())
    }
}

/// Horizontally mirrors a packed straight-alpha RGBA8 buffer.
#[must_use]
pub fn mirror_rgba_horizontal(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let row_bytes = w.saturating_mul(4);
    let expected = row_bytes.saturating_mul(h);
    if w == 0 || h == 0 || rgba.len() < expected {
        return rgba.to_vec();
    }
    let mut out = vec![0u8; expected];
    for (src_row, dst_row) in rgba
        .chunks_exact(row_bytes)
        .zip(out.chunks_exact_mut(row_bytes))
    {
        let (src_pixels, _) = src_row.as_chunks::<4>();
        let (dst_pixels, _) = dst_row.as_chunks_mut::<4>();
        for (src_px, dst_px) in src_pixels.iter().zip(dst_pixels.iter_mut().rev()) {
            *dst_px = *src_px;
        }
    }
    out
}

/// Applies zoom crop, rotation, and horizontal/vertical flip in one pass.
#[must_use]
pub fn process_frame(
    rgba: &[u8],
    width: u32,
    height: u32,
    adj: &CameraAdjustments,
) -> (Vec<u8>, u32, u32) {
    let src_w = width as usize;
    let src_h = height as usize;
    let expected = src_w.saturating_mul(src_h).saturating_mul(4);
    if src_w == 0 || src_h == 0 || rgba.len() < expected {
        return (rgba.to_vec(), width, height);
    }

    let is_identity = !adj.mirrored
        && !adj.flip_vertical
        && adj.rotation == CameraRotation::Deg0
        && adj.zoom_pct == MIN_ZOOM_PCT;
    if is_identity {
        return (rgba[..expected].to_vec(), width, height);
    }

    let is_mirror_only = adj.mirrored
        && !adj.flip_vertical
        && adj.rotation == CameraRotation::Deg0
        && adj.zoom_pct == MIN_ZOOM_PCT;
    if is_mirror_only {
        return (mirror_rgba_horizontal(rgba, width, height), width, height);
    }

    let zoom = f32::from(adj.zoom_pct.clamp(MIN_ZOOM_PCT, MAX_ZOOM_PCT)) / 100.0;
    let crop_w = ((src_w as f32 / zoom).round() as usize).clamp(1, src_w);
    let crop_h = ((src_h as f32 / zoom).round() as usize).clamp(1, src_h);
    let crop_x0 = (src_w - crop_w) / 2;
    let crop_y0 = (src_h - crop_h) / 2;

    let (dst_w, dst_h) = if adj.rotation.swaps_axes() {
        (src_h, src_w)
    } else {
        (src_w, src_h)
    };
    let dst_bpr = dst_w.saturating_mul(4);
    let mut out = vec![0u8; dst_bpr.saturating_mul(dst_h)];
    let (src_pixels, _) = rgba[..expected].as_chunks::<4>();

    for (dy, dst_row) in out.chunks_exact_mut(dst_bpr).enumerate() {
        let (dst_pxs, _) = dst_row.as_chunks_mut::<4>();
        for (dx, dst_px) in dst_pxs.iter_mut().enumerate() {
            let fx = if adj.mirrored { dst_w - 1 - dx } else { dx };
            let fy = if adj.flip_vertical {
                dst_h - 1 - dy
            } else {
                dy
            };
            // Map flipped display coordinates through inverse clockwise rotation back into crop space.
            let (nx, ny, nw, nh) = match adj.rotation {
                CameraRotation::Deg0 => (fx, fy, dst_w, dst_h),
                CameraRotation::Deg90 => (fy, dst_w - 1 - fx, dst_h, dst_w),
                CameraRotation::Deg180 => (dst_w - 1 - fx, dst_h - 1 - fy, dst_w, dst_h),
                CameraRotation::Deg270 => (dst_h - 1 - fy, fx, dst_h, dst_w),
            };
            let sx = crop_x0 + (nx.saturating_mul(crop_w)) / nw;
            let sy = crop_y0 + (ny.saturating_mul(crop_h)) / nh;
            let src_idx = sy.saturating_mul(src_w).saturating_add(sx);
            let Some(&px) = src_pixels.get(src_idx) else {
                continue;
            };
            *dst_px = px;
        }
    }

    (out, dst_w as u32, dst_h as u32)
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::{
        CameraAdjustments, CameraOverlayGuide, CameraRotation, mirror_rgba_horizontal,
        process_frame,
    };

    #[tear_pbt::test]
    fn image_ops_identity_mirror_rotate_and_zoom_invariants() {
        property(gens::constant(()), |_cx, ()| {
            let src = vec![
                10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, // row 0
                100, 110, 120, 255, 130, 140, 150, 255, 160, 170, 180, 255, // row 1
            ];
            let flipped = mirror_rgba_horizontal(&src, 3, 2);
            prop_assert_eq!(mirror_rgba_horizontal(&flipped, 3, 2), src);

            // Identity fast path returns identical bytes.
            let id_adj = CameraAdjustments {
                mirrored: false,
                ..CameraAdjustments::default()
            };
            let (out, w, h) = process_frame(&src, 3, 2, &id_adj);
            prop_assert_eq!((w, h), (3, 2));
            prop_assert_eq!(out, src);

            // Four 90-degree clockwise rotations restore original image.
            let mut rot_buf = src.clone();
            let (mut rw, mut rh) = (3u32, 2u32);
            let rot_adj = CameraAdjustments {
                mirrored: false,
                rotation: CameraRotation::Deg90,
                ..CameraAdjustments::default()
            };
            for _ in 0..4 {
                let (next, nw, nh) = process_frame(&rot_buf, rw, rh, &rot_adj);
                rot_buf = next;
                rw = nw;
                rh = nh;
            }
            prop_assert_eq!((rw, rh), (3, 2));
            prop_assert_eq!(rot_buf, src);

            // Extreme zoom and flips preserve output dimensions without panicking.
            let extreme = CameraAdjustments {
                mirrored: true,
                flip_vertical: true,
                rotation: CameraRotation::Deg270,
                zoom_pct: 300,
                guide: CameraOverlayGuide::Thirds,
                ..CameraAdjustments::default()
            };
            prop_assert!(extreme.check_invariants().is_ok());
            let (ext_out, ew, eh) = process_frame(&src, 3, 2, &extreme);
            prop_assert_eq!((ew, eh), (2, 3));
            prop_assert_eq!(ext_out.len(), 2 * 3 * 4);
        })
        .check();
    }
}
