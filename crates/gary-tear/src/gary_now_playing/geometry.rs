//! Geometry-invariance snapshot helpers for the `gary.now-playing` Tear model.

use gary_core::Event;
use gary_plugin_sdk::ui::{ArtworkProps, PanelProps, UiNode};
use gary_shell::ui_lower::{RenderAssets, RenderOptions, render_tree_to_el};
use gary_types::Rect;
use gary_types::{
    CapabilityName, NowPlayingSnapshot, Topic, TopicCapability, TopicPayload, WallTime,
};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{El, Env, Pixels, Runtime, col};
use serde_json::Value;
use tear_host::Failure;

use crate::plugin_harness::PluginHarness;
use crate::ui_check::{PANEL_SHADOW_PAD, VisualOpts, dark_tokens};

fn check_artwork_pixels() -> Result<(), Failure> {
    struct ArtworkState {
        pixels: Pixels,
        tokens: gary_ui::ThemeTokens,
        root: UiNode,
    }
    fn view(s: &ArtworkState, _cx: &mut rune::Cx<ArtworkState>) -> El {
        let opts = RenderOptions {
            on_event: None,
            assets: RenderAssets {
                now_playing_artwork: Some(&s.pixels),
                ..RenderAssets::default()
            },
            hovered_marquees: None,
            panel_open: true,
        };
        col()
            .w_full()
            .h_full()
            .items_start()
            .child(render_tree_to_el(&s.tokens, &s.root, opts))
    }

    let mut rgba = Vec::with_capacity(32 * 32 * 4);
    for _ in 0..(32 * 32) {
        rgba.extend_from_slice(&[255, 107, 53, 255]);
    }
    let pixels = Pixels::from_rgba(32, 32, rgba);
    let tokens = dark_tokens();
    let root_node = UiNode::Panel(PanelProps {
        width: 296.0,
        children: vec![UiNode::NowPlayingArtwork(ArtworkProps {
            size: 48.0,
            radius: Some(8.0),
        })],
    });
    let mut rt = Runtime::new(
        ArtworkState {
            pixels,
            tokens,
            root: root_node,
        },
        view,
        (360.0, 140.0),
        Env::new(true, 2.0),
    );
    rt.transparent = true;
    rt.settle_all();
    let _ = rt.frame(0.0);
    let elements = rt.elements();
    let art = elements
        .iter()
        .find(|e| {
            e.role == "image" && (e.rect[2] - 48.0).abs() <= 1.0 && (e.rect[3] - 48.0).abs() <= 1.0
        })
        .ok_or_else(|| {
            Failure::assert(
                "np-artwork-role-missing",
                "expected NowPlayingArtwork with role=\"image\" and 48x48 bounds",
            )
        })?;
    let gpu = Gpu::headless();
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let target = Offscreen::new(&gpu.device, 720, 280);
    renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
    let buf = target.read(&gpu.device);
    let cx = ((art.rect[0] + art.rect[2] * 0.5) * 2.0) as usize;
    let cy = ((art.rect[1] + art.rect[3] * 0.5) * 2.0) as usize;
    let off = (cy * 720 + cx) * 4;
    let px = [buf[off], buf[off + 1], buf[off + 2], buf[off + 3]];
    if px[0] < 200 || px[1] < 80 || px[1] > 140 || px[2] > 90 || px[3] < 240 {
        return Err(Failure::assert(
            "np-artwork-pixels-mismatch",
            format!(
                "expected coral artwork pixel near [255,107,53,255] at ({cx},{cy}), got {px:?}"
            ),
        ));
    }
    Ok(())
}

pub(super) fn check_visual_matrix(harness: &mut PluginHarness) -> Result<(), Failure> {
    check_artwork_pixels()?;
    let tc = TopicCapability::try_new(CapabilityName::NowPlaying)
        .ok_or_else(|| Failure::assert("np-cap", "now-playing capability has no topic"))?;
    let cases = [
        NowPlayingSnapshot {
            title: Some("Short".to_owned()),
            artist: Some("Artist".to_owned()),
            album: Some("Album".to_owned()),
            is_playing: true,
            duration: Some(210.0),
            elapsed: Some(60.0),
            ..NowPlayingSnapshot::default()
        },
        NowPlayingSnapshot {
            title: Some("A Very Long Song Title That Definitely Overflows The Panel".to_owned()),
            artist: Some("An Extraordinarily Long Artist Name".to_owned()),
            album: Some("Deluxe Anniversary Edition Album".to_owned()),
            is_playing: false,
            duration: Some(312.0),
            elapsed: Some(312.0),
            ..NowPlayingSnapshot::default()
        },
    ];
    let opts = VisualOpts::panel(PANEL_SHADOW_PAD).allow_marquee(true);
    for (idx, snap) in cases.into_iter().enumerate() {
        harness.now_ms += 10;
        let now = harness.now();
        harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::NowPlaying(std::sync::Arc::new(snap)),
            },
        );
        harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
        let _ = harness.check_bar_and_panel_visuals("gary.now-playing", Some("panel"), &opts)?;
        if idx == 1 {
            let before_hover = harness.check_surface_layout(
                "gary.now-playing",
                "panel",
                crate::ui_check::PANEL_VIEWPORT,
                &opts,
            )?;
            let mkey = before_hover
                .iter()
                .find_map(|e| e.key.as_deref().filter(|k| k.starts_with("marquee:")))
                .map(str::to_owned)
                .ok_or_else(|| {
                    Failure::assert(
                        "np-marquee-key-missing",
                        "expected marquee: element on long song title before hover bounce check",
                    )
                })?;
            let _ = harness.hover("gary.now-playing:panel", mkey)?;
            let after_hover = harness.check_surface_layout(
                "gary.now-playing",
                "panel",
                crate::ui_check::PANEL_VIEWPORT,
                &opts,
            )?;
            crate::ui_check::assert_no_bounce("np-panel-rune-bounce", &before_hover, &after_hover)?;
        }
    }
    Ok(())
}

const GEOMETRY_TOL: f32 = 0.01;

#[derive(Clone, Debug)]
pub(super) struct GeometrySnapshot {
    pub(super) mounted_panel: Option<[f32; 4]>,
    pub(super) measured_panel: Option<[f32; 4]>,
    pub(super) panel_elements: Vec<Value>,
    pub(super) bar_elements: Vec<Value>,
    pub(super) bar_pill: Option<[f32; 4]>,
}

pub(super) fn core_rect_to_arr(r: Rect) -> [f32; 4] {
    [
        r.origin.x as f32,
        r.origin.y as f32,
        r.size.width as f32,
        r.size.height as f32,
    ]
}

pub(super) fn parse_rect(el: &Value) -> Result<[f32; 4], Failure> {
    let arr = el
        .get("rect")
        .and_then(Value::as_array)
        .filter(|a| a.len() == 4)
        .ok_or_else(|| Failure::assert("missing-rect", format!("element missing rect: {el}")))?;
    let mut out = [0.0f32; 4];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = arr
            .get(i)
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .ok_or_else(|| Failure::assert("bad-rect", format!("non-numeric rect[{i}]: {el}")))?;
    }
    Ok(out)
}

fn elem_identity(el: &Value) -> String {
    if let Some(k) = el.get("key").and_then(Value::as_str) {
        return format!("key:{k}");
    }
    if let Some(l) = el.get("label").and_then(Value::as_str) {
        return format!("label:{l}");
    }
    let path = el.get("path").and_then(Value::as_str).unwrap_or("");
    let role = el.get("role").and_then(Value::as_str).unwrap_or("");
    format!("{role}@{path}")
}

fn has_excluded_ancestor(elements: &[Value], idx: usize, exclude_slider_children: bool) -> bool {
    let mut cursor = elements[idx].get("parent").and_then(Value::as_u64);
    let mut steps = 0usize;
    while let Some(p_u64) = cursor {
        let p = p_u64 as usize;
        if p >= elements.len() || steps >= elements.len() {
            break;
        }
        if elements[p]
            .get("key")
            .and_then(Value::as_str)
            .is_some_and(|k| {
                k.starts_with("marquee:") || (exclude_slider_children && k.starts_with("slider:"))
            })
        {
            return true;
        }
        cursor = elements[p].get("parent").and_then(Value::as_u64);
        steps += 1;
    }
    false
}

fn fixed_rects(
    elements: &[Value],
    exclude_slider_children: bool,
) -> Result<Vec<(String, [f32; 4])>, Failure> {
    elements
        .iter()
        .enumerate()
        .filter(|(i, _)| !has_excluded_ancestor(elements, *i, exclude_slider_children))
        .map(|(_, el)| Ok((elem_identity(el), parse_rect(el)?)))
        .collect()
}

fn assert_rect_close(
    tag: &'static str,
    label: &str,
    expected: [f32; 4],
    actual: [f32; 4],
) -> Result<(), Failure> {
    if (0..4).all(|i| (expected[i] - actual[i]).abs() <= GEOMETRY_TOL) {
        Ok(())
    } else {
        Err(Failure::assert(
            tag,
            format!("{label} bounced: expected {expected:?}, got {actual:?}"),
        ))
    }
}

fn assert_opt_rect_close(
    tag: &'static str,
    label: &str,
    expected: Option<[f32; 4]>,
    actual: Option<[f32; 4]>,
) -> Result<(), Failure> {
    match (expected, actual) {
        (Some(e), Some(a)) => assert_rect_close(tag, label, e, a),
        (None, None) => Ok(()),
        (e, a) => Err(Failure::mismatch(tag, format!("{e:?}"), format!("{a:?}"))),
    }
}

fn assert_fixed_rects_close(
    tag: &'static str,
    expected: &[(String, [f32; 4])],
    actual: &[(String, [f32; 4])],
) -> Result<(), Failure> {
    if expected.len() != actual.len() {
        return Err(Failure::mismatch(
            tag,
            format!("{} elements", expected.len()),
            format!("{} elements", actual.len()),
        ));
    }
    for ((ek, er), (ak, ar)) in expected.iter().zip(actual.iter()) {
        if ek != ak {
            return Err(Failure::mismatch(tag, ek.clone(), ak.clone()));
        }
        assert_rect_close(tag, ek, *er, *ar)?;
    }
    Ok(())
}

pub(super) fn assert_geometry_unchanged(
    phase: &str,
    before: &GeometrySnapshot,
    after: &GeometrySnapshot,
    exclude_slider_children: bool,
) -> Result<(), Failure> {
    assert_opt_rect_close(
        "mounted-panel-bounce",
        &format!("{phase}: mounted panel"),
        before.mounted_panel,
        after.mounted_panel,
    )?;
    assert_opt_rect_close(
        "measured-panel-bounce",
        &format!("{phase}: measured panel"),
        before.measured_panel,
        after.measured_panel,
    )?;
    assert_opt_rect_close(
        "bar-pill-bounce",
        &format!("{phase}: bar pill"),
        before.bar_pill,
        after.bar_pill,
    )?;
    assert_fixed_rects_close(
        "panel-geometry-bounce",
        &fixed_rects(&before.panel_elements, exclude_slider_children)?,
        &fixed_rects(&after.panel_elements, exclude_slider_children)?,
    )?;
    assert_fixed_rects_close(
        "bar-geometry-bounce",
        &fixed_rects(&before.bar_elements, false)?,
        &fixed_rects(&after.bar_elements, false)?,
    )
}
