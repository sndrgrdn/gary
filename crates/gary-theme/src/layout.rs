//! Pure cover-flow carousel geometry matching the original Swift `Picker.swift` math.

/// Expanded center card width in points.
pub const EXPANSION_WIDTH: f32 = 768.0;
/// Expanded center card height in points.
pub const EXPANDED_HEIGHT: f32 = 475.0;
/// Flanking slice width in points.
pub const SLICE_WIDTH: f32 = 84.0;
/// Flanking slice base height in points.
pub const SLICE_HEIGHT: f32 = 440.0;
/// Horizontal gap between adjacent cards in points.
pub const CAROUSEL_GAP: f32 = 10.0;
/// Center-to-center step per flanking slot (`SLICE_WIDTH + CAROUSEL_GAP`).
pub const CAROUSEL_STEP: f32 = SLICE_WIDTH + CAROUSEL_GAP;
/// Top padding above the deck in points.
pub const TOP_MARGIN: f32 = 30.0;
/// Vertical gap between the deck and the caption pill in points.
pub const CAPTION_GAP: f32 = 26.0;
/// Caption pill height in points.
pub const CAPTION_HEIGHT: f32 = 40.0;
/// Total height reserved beneath the deck for caption pill chrome.
pub const CHROME_HEIGHT: f32 = 104.0;

/// One card slot rectangle in carousel-local coordinates (`[x, y, w, h]`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SlotFrame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl SlotFrame {
    /// Returns `true` when `(px, py)` falls inside this slot rectangle.
    #[must_use]
    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.width && py >= self.y && py <= self.y + self.height
    }
}

/// Visible slot descriptor referencing an index into the filtered theme list.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct VisibleSlot {
    pub relative: i32,
    pub match_index: usize,
}

/// Computed deck dimensions and origin inside a display viewport.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CarouselLayout {
    pub display_width: f32,
    pub display_height: f32,
    pub container_width: f32,
    pub expanded_width: f32,
    pub expanded_height: f32,
    pub slice_width: f32,
    pub slice_height: f32,
    pub gap: f32,
    pub step: f32,
    pub preview_x: f32,
    pub radius: i32,
    pub origin_x: f32,
    pub origin_y: f32,
    pub content_height: f32,
}

/// Computes carousel geometry for a display of size `(display_w, display_h)`.
///
/// Scales card dimensions proportionally when `display_w < 920.0` so small viewports still show
/// the centered preview plus flanking slices without clipping.
#[must_use]
pub fn compute_layout(display_w: f32, display_h: f32) -> CarouselLayout {
    let dw = display_w.max(320.0);
    let dh = display_h.max(240.0);
    let scale = if dw < 920.0 {
        ((dw - 40.0) / EXPANSION_WIDTH).clamp(0.42, 1.0)
    } else {
        1.0
    };
    let expanded_width = EXPANSION_WIDTH * scale;
    let expanded_height = EXPANDED_HEIGHT * scale;
    let slice_width = SLICE_WIDTH * scale;
    let slice_height = SLICE_HEIGHT * scale;
    let gap = CAROUSEL_GAP * scale;
    let step = slice_width + gap;
    let max_container = expanded_width + 13.0 * step + 40.0 * scale;
    let container_width = (dw - 80.0).max(expanded_width).min(max_container);
    let radius =
        (((container_width - expanded_width) / (2.0 * step)).ceil() as i32 + 1).clamp(1, 16);
    let preview_x = (container_width - expanded_width) * 0.5;
    let content_height = TOP_MARGIN + expanded_height + CHROME_HEIGHT;
    let origin_x = (dw - container_width) * 0.5;
    let origin_y = ((dh - content_height) * 0.5 + TOP_MARGIN).max(TOP_MARGIN);

    CarouselLayout {
        display_width: dw,
        display_height: dh,
        container_width,
        expanded_width,
        expanded_height,
        slice_width,
        slice_height,
        gap,
        step,
        preview_x,
        radius,
        origin_x,
        origin_y,
        content_height,
    }
}

/// Computes the slot frame for `relative` offset from the centered card (`0`).
#[must_use]
pub fn slot_frame(relative: i32, layout: &CarouselLayout) -> SlotFrame {
    if relative == 0 {
        return SlotFrame {
            x: layout.preview_x,
            y: 0.0,
            width: layout.expanded_width,
            height: layout.expanded_height,
        };
    }
    let distance = relative.unsigned_abs() as f32;
    let ratio = distance / (layout.radius as f32 + 0.6);
    let height = layout.slice_height * (1.0 - ratio * ratio).max(0.05).sqrt();
    let x = if relative < 0 {
        layout.preview_x - distance * layout.step
    } else {
        layout.preview_x + layout.expanded_width + layout.gap + (distance - 1.0) * layout.step
    };
    SlotFrame {
        x,
        y: (layout.expanded_height - height) * 0.5,
        width: layout.slice_width,
        height,
    }
}

/// Computes continuous corner radius (`clamp(min(w, h) * 0.12, 8, 18)`) for `frame`.
#[must_use]
pub fn slot_corner_radius(frame: SlotFrame) -> f32 {
    (frame.width.min(frame.height) * 0.12).clamp(8.0, 18.0)
}

/// Computes outer-edge fade opacity (`0.0` at or beyond `radius`, else `1.0`).
#[must_use]
pub fn slot_opacity(relative: i32, radius: i32) -> f32 {
    if relative.abs() >= radius { 0.0 } else { 1.0 }
}

/// Computes visible slots sorted furthest-first (descending `|relative|`, selected card last).
#[must_use]
pub fn visible_slots(matching_len: usize, selected_idx: usize, radius: i32) -> Vec<VisibleSlot> {
    if matching_len == 0 || radius <= 0 {
        return Vec::new();
    }
    let pos = selected_idx.min(matching_len - 1);
    let wrap = matching_len >= (2 * radius as usize + 2);
    let mut slots = Vec::new();
    if wrap {
        let len_i = matching_len as i32;
        let pos_i = pos as i32;
        for rel in -radius..=radius {
            let idx = (pos_i + rel).rem_euclid(len_i) as usize;
            slots.push(VisibleSlot {
                relative: rel,
                match_index: idx,
            });
        }
    } else {
        for idx in 0..matching_len {
            let rel = idx as i32 - pos as i32;
            if rel.abs() <= radius {
                slots.push(VisibleSlot {
                    relative: rel,
                    match_index: idx,
                });
            }
        }
    }
    slots.sort_by(|a, b| {
        b.relative
            .abs()
            .cmp(&a.relative.abs())
            .then_with(|| a.relative.cmp(&b.relative))
    });
    slots
}

/// Returns the topmost visible slot hit by display-local `(x, y)`, excluding outer faded cards.
#[must_use]
pub fn hit_test(
    x: f32,
    y: f32,
    layout: &CarouselLayout,
    slots: &[VisibleSlot],
) -> Option<VisibleSlot> {
    let lx = x - layout.origin_x;
    let ly = y - layout.origin_y;
    slots
        .iter()
        .rev()
        .copied()
        .filter(|s| s.relative.abs() < layout.radius)
        .find(|s| slot_frame(s.relative, layout).contains(lx, ly))
}
