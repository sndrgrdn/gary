//! Shared thread-local offscreen Metal GPU pixel checks for `ui_check`.

use std::cell::RefCell;

use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{ElementInfo, Runtime};
use tear_host::Failure;

use super::{CheckState, SCALE, VisualOpts, find_card_rect};

struct SharedGpu {
    gpu: Gpu,
    renderer: Renderer,
    target: Option<Offscreen>,
}

impl SharedGpu {
    fn new() -> Self {
        let gpu = Gpu::headless();
        let renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
        Self {
            gpu,
            renderer,
            target: None,
        }
    }
}

thread_local! {
    static SHARED_GPU: RefCell<Option<SharedGpu>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy)]
struct PxRect {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl PxRect {
    fn from_pt([x, y, w, h]: [f32; 4], pad_px: i32) -> Self {
        Self {
            x0: (x * SCALE).floor() as i32 - pad_px,
            y0: (y * SCALE).floor() as i32 - pad_px,
            x1: ((x + w) * SCALE).ceil() as i32 + pad_px,
            y1: ((y + h) * SCALE).ceil() as i32 + pad_px,
        }
    }

    fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
}

pub(crate) fn pixel_at(buf: &[u8], width: usize, x: i32, y: i32) -> Option<[u8; 4]> {
    if x < 0 || y < 0 {
        return None;
    }
    let idx = (y as usize).checked_mul(width)?.checked_add(x as usize)?;
    let off = idx.checked_mul(4)?;
    Some([
        *buf.get(off)?,
        *buf.get(off + 1)?,
        *buf.get(off + 2)?,
        *buf.get(off + 3)?,
    ])
}

pub(crate) fn luma([r, g, b, _]: [u8; 4]) -> f32 {
    0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)
}

pub(crate) fn chroma([r, g, b, _]: [u8; 4]) -> u8 {
    r.max(g).max(b).saturating_sub(r.min(g).min(b))
}

pub(crate) fn color_dist([r, g, b, _]: [u8; 4], [wr, wg, wb]: [u8; 3]) -> i32 {
    (i32::from(r) - i32::from(wr)).abs()
        + (i32::from(g) - i32::from(wg)).abs()
        + (i32::from(b) - i32::from(wb)).abs()
}

pub(crate) fn solid_pixels(w: u32, h: u32, [r, g, b]: [u8; 3]) -> rune::Pixels {
    let count = (w as usize).saturating_mul(h as usize);
    let mut rgba = Vec::with_capacity(count.saturating_mul(4));
    for _ in 0..count {
        rgba.extend_from_slice(&[r, g, b, 255]);
    }
    rune::Pixels::from_rgba(w, h, rgba)
}

pub(crate) fn render_to_rgba<S: 'static>(
    rt: &mut Runtime<S>,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, Failure> {
    SHARED_GPU.with(|cell| {
        let mut slot = cell.borrow_mut();
        let sg = slot.get_or_insert_with(SharedGpu::new);
        let needs_new = sg
            .target
            .as_ref()
            .is_none_or(|t| t.width != width || t.height != height);
        if needs_new {
            sg.target = Some(Offscreen::new(&sg.gpu.device, width, height));
        }
        if let Some(target) = sg.target.as_ref() {
            sg.renderer
                .render_runtime_to_offscreen(&sg.gpu.device, &sg.gpu.queue, target, rt);
            Ok(target.read(&sg.gpu.device))
        } else {
            Err(Failure::assert(
                "ui-gpu-no-target",
                "failed to allocate offscreen target",
            ))
        }
    })
}

const ROGUE_CHROMA_THRESHOLD: u8 = 65;

fn is_chromatic(c: rune::Color) -> bool {
    let max = c.r.max(c.g).max(c.b);
    let min = c.r.min(c.g).min(c.b);
    c.a > 0.05 && (max - min) > 0.08
}

fn push_border_strips(rects: &mut Vec<PxRect>, rect: [f32; 4], thickness_px: i32) {
    let r = PxRect::from_pt(rect, 2);
    rects.push(PxRect {
        x0: r.x0,
        y0: r.y0,
        x1: r.x1,
        y1: (r.y0 + thickness_px).min(r.y1),
    });
    rects.push(PxRect {
        x0: r.x0,
        y0: (r.y1 - thickness_px).max(r.y0),
        x1: r.x1,
        y1: r.y1,
    });
    rects.push(PxRect {
        x0: r.x0,
        y0: r.y0,
        x1: (r.x0 + thickness_px).min(r.x1),
        y1: r.y1,
    });
    rects.push(PxRect {
        x0: (r.x1 - thickness_px).max(r.x0),
        y0: r.y0,
        x1: r.x1,
        y1: r.y1,
    });
}

fn collect_chroma_exclusions(elements: &[ElementInfo]) -> Vec<PxRect> {
    let mut rects = Vec::new();
    for el in elements {
        let [_, _, w, h] = el.rect;
        if w <= 0.0 || h <= 0.0 {
            continue;
        }
        let is_image = el.role == "image";
        let colored_text = el.text.is_some() && el.text_color.is_some_and(is_chromatic);
        // Only exempt small colored fills (swatches, carets, dots, active pills, slider fills),
        // never large containers that could mask rogue chroma strips inside their bounds.
        let small_colored_fill =
            w <= 80.0 && h <= 36.0 && el.effective_fill.is_some_and(is_chromatic);
        if is_image || colored_text || small_colored_fill {
            rects.push(PxRect::from_pt(el.rect, 2));
        }
        if el.border_color.is_some_and(is_chromatic) {
            push_border_strips(&mut rects, el.rect, 6);
        }
    }
    rects
}

pub(super) fn render_and_check_gpu(
    rt: &mut Runtime<CheckState>,
    viewport: (f32, f32),
    opts: &VisualOpts<'_>,
    tag: &str,
    settled: bool,
) -> Result<Option<f32>, Failure> {
    let elements = rt.elements();
    let card = find_card_rect(&elements, opts, viewport);
    let (tw, th) = if opts.check_shadow
        && let Some(r) = card
    {
        (
            ((r[2] + opts.shadow_pad * 2.0) * SCALE).ceil().max(4.0) as u32,
            ((r[3] + opts.shadow_pad * 2.0) * SCALE).ceil().max(4.0) as u32,
        )
    } else {
        (
            (viewport.0 * SCALE).ceil().max(4.0) as u32,
            (viewport.1 * SCALE).ceil().max(4.0) as u32,
        )
    };
    if opts.check_shadow && card.is_some() {
        rt.set_viewport((tw as f32 / SCALE, th as f32 / SCALE), SCALE);
        if settled {
            rt.settle_all();
            let _ = rt.frame(0.0);
        } else {
            let _ = rt.frame(1.0 / 60.0);
        }
    }
    let elements = rt.elements();
    let card = find_card_rect(&elements, opts, viewport);
    let buf = render_to_rgba(rt, tw, th).map_err(|_| Failure::assert("ui-gpu-no-target", tag))?;
    let w = tw as usize;
    let h = th as usize;
    let Some(card_rect) = card else {
        if opts.allow_empty_surface {
            return Ok(None);
        }
        return Err(Failure::assert("ui-gpu-no-card", tag));
    };
    let card_px = PxRect::from_pt(card_rect, 0);
    let x0 = card_px.x0.max(0);
    let y0 = card_px.y0.max(0);
    let x1 = card_px.x1.min(w as i32);
    let y1 = card_px.y1.min(h as i32);

    let exclusions = collect_chroma_exclusions(&elements);
    let mut ink_count = 0usize;
    let mut luma_sum = 0.0f64;
    let mut luma_count = 0u64;
    let mut rogue = 0usize;
    let mut first_rogue: Option<(i32, i32, [u8; 4])> = None;

    for y in y0..y1 {
        for x in x0..x1 {
            let Some(px) = pixel_at(&buf, w, x, y) else {
                continue;
            };
            if px[3] >= 32 {
                ink_count += 1;
                luma_sum += f64::from(luma(px));
                luma_count += 1;
            }
            if !exclusions.iter().any(|r| r.contains(x, y))
                && px[3] >= 24
                && chroma(px) >= ROGUE_CHROMA_THRESHOLD
            {
                rogue += 1;
                if first_rogue.is_none() {
                    first_rogue = Some((x, y, px));
                }
            }
        }
    }

    if rogue > 0 {
        return Err(Failure::assert(
            "ui-gpu-rogue-chroma",
            format!("{tag}: found {rogue} rogue chroma pixels (first: {first_rogue:?})"),
        ));
    }

    if settled {
        if ink_count < opts.min_fg_ink && !opts.allow_empty_surface {
            return Err(Failure::assert(
                "ui-gpu-blank",
                format!("{tag}: only {ink_count} visible pixels inside card {card_rect:?}"),
            ));
        }
        if opts.check_shadow && opts.shadow_pad > 0.0 {
            let mut max_shadow = 0u8;
            let sy0 = (card_px.y1 + 1).max(0);
            let sy1 = (card_px.y1 + (opts.shadow_pad * SCALE).ceil() as i32).min(h as i32);
            for y in sy0..sy1 {
                for x in (card_px.x0 + 24).min(x1)..(card_px.x1 - 24).max(x0) {
                    if let Some(px) = pixel_at(&buf, w, x, y) {
                        max_shadow = max_shadow.max(px[3]);
                    }
                }
            }
            if max_shadow < 3 {
                return Err(Failure::assert(
                    "ui-gpu-shadow-missing",
                    format!(
                        "{tag}: expected drop shadow below {card_rect:?}, got max alpha {max_shadow}"
                    ),
                ));
            }
            for x in 0..w as i32 {
                for (edge, y) in [("top", 0), ("bottom", h as i32 - 1)] {
                    if let Some(px) = pixel_at(&buf, w, x, y)
                        && px[3] != 0
                    {
                        return Err(Failure::assert(
                            "ui-gpu-edge-bleed",
                            format!("{tag}: {edge} edge ({x},{y}) leaked alpha={}", px[3]),
                        ));
                    }
                }
            }
            for y in 0..h as i32 {
                for (edge, x) in [("left", 0), ("right", w as i32 - 1)] {
                    if let Some(px) = pixel_at(&buf, w, x, y)
                        && px[3] != 0
                    {
                        return Err(Failure::assert(
                            "ui-gpu-edge-bleed",
                            format!("{tag}: {edge} edge ({x},{y}) leaked alpha={}", px[3]),
                        ));
                    }
                }
            }
        }
    }

    let mean_luma = if opts.allow_empty_surface && ink_count < opts.min_fg_ink {
        None
    } else {
        (luma_count > 0).then(|| (luma_sum / luma_count as f64) as f32)
    };
    Ok(mean_luma)
}
