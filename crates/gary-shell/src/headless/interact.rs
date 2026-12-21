//! Headless Rune UI interaction helpers (`Click`, `Hover`, `Scroll`) for native plugin surfaces
//! and bars.

use std::cell::RefCell;
use std::rc::Rc;

use gary_plugin_sdk::UiEvent;
use gary_types::{PluginId, PluginKind, SlotKey};
use rune::{ElementInfo, Runtime, col};

use crate::driver::RenderCtx;
use crate::ui_lower::UiEventSink;

use super::{CachedHeadlessState, HeadlessEngine, SurfaceSnapshot, normalize_frame_size};

/// Interactive headless action dispatched against a rendered Rune tree.
pub(crate) enum HeadlessInteraction<'a> {
    Click(&'a str),
    Hover(&'a str),
    Scroll { dx: f32, dy: f32 },
}

/// Result of running a [`HeadlessInteraction`] against a surface or bar.
pub(crate) struct InteractionOutcome<T> {
    pub(crate) matched: bool,
    pub(crate) events: Vec<T>,
}

impl HeadlessEngine {
    pub(crate) fn interact_surface(
        &mut self,
        snapshot: SurfaceSnapshot,
        logical_size: (f32, f32),
        interaction: HeadlessInteraction<'_>,
    ) -> InteractionOutcome<UiEvent> {
        let ((w, h), scale, _) = normalize_frame_size(logical_size, 1.0);
        let collected: Rc<RefCell<Vec<UiEvent>>> = Rc::new(RefCell::new(Vec::new()));
        let sink_events = Rc::clone(&collected);
        let sink: UiEventSink = Rc::new(move |ev| sink_events.borrow_mut().push(ev));
        let symbols = self.symbols.clone();
        let artwork_cache = self.artwork_cache.clone();
        let icon_cache = self.icon_cache.clone();
        let matched = self.with_runtime(
            (w, h),
            scale,
            true,
            false,
            Box::new(move |_cx| {
                col()
                    .w_full()
                    .h_full()
                    .child(snapshot.runtime.render_surface_el(
                        &snapshot.surface,
                        &snapshot.tokens,
                        RenderCtx {
                            sink: Some(Rc::clone(&sink)),
                            symbols: symbols.as_ref(),
                            artwork_cache: artwork_cache.as_ref(),
                            artwork_url: snapshot.artwork_url.as_deref(),
                            icon_cache: icon_cache.as_ref(),
                            failure_sink: None,
                            panel_open: false,
                        },
                    ))
            }),
            |rt| apply_headless_interaction(rt, interaction),
        );
        let events = std::mem::take(&mut *collected.borrow_mut());
        InteractionOutcome { matched, events }
    }

    pub(crate) fn interact_bar(
        &mut self,
        bar: crate::bar_layout::BarSnapshot,
        interaction: HeadlessInteraction<'_>,
    ) -> InteractionOutcome<(SlotKey, UiEvent)> {
        let size = ((bar.display.frame.size.width as f32).max(1.0), bar.height);
        let ((w, h), scale, _) = normalize_frame_size(size, 1.0);
        let collected: Rc<RefCell<Vec<(SlotKey, UiEvent)>>> = Rc::new(RefCell::new(Vec::new()));
        let sink_events = Rc::clone(&collected);
        let matched = self.with_runtime(
            (w, h),
            scale,
            true,
            false,
            Box::new(move |cx| {
                bar.render_with_sinks(cx, |plugin: &PluginId| {
                    let slot = SlotKey::new(plugin.clone(), PluginKind::BarWidget);
                    let events = Rc::clone(&sink_events);
                    Some(Rc::new(move |ev| {
                        events.borrow_mut().push((slot.clone(), ev));
                    }))
                })
            }),
            |rt| apply_headless_interaction(rt, interaction),
        );
        let events = std::mem::take(&mut *collected.borrow_mut());
        InteractionOutcome { matched, events }
    }
}

const INTERACT_DT: f64 = 1.0 / 60.0;

fn target_click_point(e: &ElementInfo) -> (f32, f32) {
    let r = if e.visible[2].is_finite()
        && e.visible[3].is_finite()
        && e.visible[2] > 0.0
        && e.visible[3] > 0.0
    {
        e.visible
    } else {
        e.rect
    };
    (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5)
}

fn find_target_center(elements: &[ElementInfo], query: &str) -> Option<(f32, f32)> {
    let has_area = |e: &ElementInfo| {
        !e.disabled
            && e.rect[2].is_finite()
            && e.rect[3].is_finite()
            && e.rect[2] > 0.0
            && e.rect[3] > 0.0
    };
    let match_pass = |pred: fn(&ElementInfo, &str) -> bool| {
        elements
            .iter()
            .find(|e| has_area(e) && pred(e, query))
            .map(target_click_point)
    };
    match_pass(|e, q| e.key.as_deref() == Some(q))
        .or_else(|| match_pass(|e, q| e.test_id.as_deref() == Some(q)))
        .or_else(|| match_pass(|e, q| e.label.as_deref() == Some(q)))
        .or_else(|| match_pass(|e, q| e.text.as_deref() == Some(q)))
        .or_else(|| {
            match_pass(|e, q| {
                e.key.as_deref().is_some_and(|k| k.eq_ignore_ascii_case(q))
                    || e.label
                        .as_deref()
                        .is_some_and(|l| l.eq_ignore_ascii_case(q))
                    || e.text.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(q))
            })
        })
}

fn apply_headless_interaction(
    rt: &mut Runtime<CachedHeadlessState>,
    interaction: HeadlessInteraction<'_>,
) -> bool {
    let _ = rt.frame(INTERACT_DT);
    match interaction {
        HeadlessInteraction::Click(query) => {
            let elements = rt.elements();
            let Some((cx, cy)) = find_target_center(&elements, query) else {
                return false;
            };
            rt.pointer_move(cx, cy);
            rt.pointer_down(cx, cy);
            rt.pointer_up(cx, cy);
            let _ = rt.frame(INTERACT_DT);
            true
        }
        HeadlessInteraction::Hover(query) => {
            let elements = rt.elements();
            let Some((cx, cy)) = find_target_center(&elements, query) else {
                return false;
            };
            rt.pointer_move(cx, cy);
            let _ = rt.frame(INTERACT_DT);
            true
        }
        HeadlessInteraction::Scroll { dx, dy } => {
            let elements = rt.elements();
            let point = elements
                .iter()
                .find(|e| {
                    e.key.as_deref().is_some_and(|k| {
                        k.starts_with("bar-pill:")
                            || crate::bar_layout::parse_bar_widget_key(k).is_some()
                    }) && e.rect[2] > 0.0
                        && e.rect[3] > 0.0
                })
                .or_else(|| elements.get(1).filter(|e| e.rect[2] > 0.0))
                .or_else(|| elements.first())
                .map(target_click_point);
            let Some((cx, cy)) = point else {
                return false;
            };
            rt.wheel_xy(cx, cy, dx, dy);
            let _ = rt.frame(INTERACT_DT);
            true
        }
    }
}
