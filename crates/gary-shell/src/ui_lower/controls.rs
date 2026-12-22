//! Interactive and status control builders lowered by [`super::render_tree_to_el`].

use std::cell::RefCell;
use std::fmt::Write as _;
use std::rc::Rc;

use gary_plugin_sdk::ui::{
    DragPhase, EmptyStateProps, IconButtonProps, MenuBarItemProps, ProgressTrack, SegmentedProps,
    SliderProps, SwitchProps, UiEvent,
};
use gary_plugin_sdk::{Percent, Tone};
use gary_ui::ThemeTokens;
use rune::{
    Align, Color, Cursor, El, GesturePhase, Phase, Shadow, TextStyle, TxHandler, WheelEvent,
    WheelHandler, col, el, row, text,
};

use super::{
    DEFAULT_BAR_PILL_GAP, DEFAULT_BAR_PILL_PX, DEFAULT_ICON_BUTTON_ICON_SIZE,
    DEFAULT_ICON_BUTTON_SIZE, DEFAULT_LABEL_SIZE, LowerCtx, apply_interactive_chrome, hover_anim,
    render_children, resolve_tone, wire_press,
};

const PIXEL_SCROLL_THRESHOLD: f32 = 12.0;

#[derive(Default)]
pub(crate) struct ScrollAccumulator {
    pending_dy: f32,
}

impl ScrollAccumulator {
    pub(super) fn push(&mut self, ev: &WheelEvent) -> Option<f32> {
        if ev.cancelled || ev.phase == GesturePhase::Ended {
            self.pending_dy = 0.0;
            return None;
        }
        if !ev.dy.is_finite() || ev.dy == 0.0 {
            return None;
        }
        if !ev.precise || ev.notch || ev.ticks.is_some() {
            self.pending_dy = 0.0;
            return Some(ev.dy);
        }
        if self.pending_dy != 0.0 && self.pending_dy.signum() != ev.dy.signum() {
            self.pending_dy = 0.0;
        }
        self.pending_dy += ev.dy;
        let steps = (self.pending_dy / PIXEL_SCROLL_THRESHOLD).trunc();
        if steps == 0.0 {
            None
        } else {
            self.pending_dy -= steps * PIXEL_SCROLL_THRESHOLD;
            Some(steps * PIXEL_SCROLL_THRESHOLD)
        }
    }
}

fn track_remainder_color(tokens: &ThemeTokens) -> Color {
    tokens.fg.alpha(if tokens.is_dark { 0.16 } else { 0.14 })
}

fn thumb_shadow() -> Shadow {
    Shadow {
        x: 0.0,
        y: 1.0,
        blur: 2.0,
        spread: 0.0,
        color: Color::srgba_u8(0, 0, 0, 64),
        inset: false,
    }
}

pub(super) fn render_menu_bar_item(
    cx: &mut LowerCtx<'_>,
    p: &MenuBarItemProps,
    depth: usize,
) -> El {
    let tokens = cx.tokens;
    let pill_key = cx.next_key("bar-pill", &p.label);
    let children = render_children(cx, &p.children, depth, true);
    let mut pill = row()
        .key(pill_key)
        .min_w(22.0)
        .h(22.0)
        .px(p.px.unwrap_or(DEFAULT_BAR_PILL_PX))
        .gap(p.gap.unwrap_or(DEFAULT_BAR_PILL_GAP))
        .radius(6.0)
        .items_center()
        .justify_center()
        .label(&p.label)
        .children(children);
    let active = p.active || cx.panel_open;
    if active {
        pill = pill.fill(tokens.selected);
    }
    if p.on_press.is_some() {
        pill = apply_interactive_chrome(pill, tokens, active);
    }
    pill = wire_press(pill, cx.on_event, p.on_press);
    if let Some(sink) = cx.on_event {
        if let Some(action) = p.on_middle_press {
            let sink = Rc::clone(sink);
            pill = pill.on_middle_press(TxHandler::any(move |_| {
                sink(UiEvent::MiddlePress(action));
            }));
        }
        if let Some(action) = p.on_scroll {
            let sink = Rc::clone(sink);
            let acc = if let Some(shared) = cx.scroll_accums {
                let mut map = shared.borrow_mut();
                Rc::clone(
                    map.entry(action)
                        .or_insert_with(|| Rc::new(RefCell::new(ScrollAccumulator::default()))),
                )
            } else {
                Rc::new(RefCell::new(ScrollAccumulator::default()))
            };
            pill = pill.on_wheel_handler(WheelHandler::any(move |ev, _| {
                if let Some(dy) = acc.borrow_mut().push(&ev) {
                    sink(UiEvent::Scroll { action, dy });
                }
                true
            }));
        }
    }
    pill
}

pub(super) fn render_slider(cx: &mut LowerCtx<'_>, p: &SliderProps, in_row: bool) -> El {
    let tokens = cx.tokens;
    let thumb = 10.0;
    let val = p.value.value();
    let fill_color = if p.disabled {
        tokens.fg.alpha(0.25)
    } else {
        resolve_tone(tokens, p.tone.unwrap_or(Tone::Fg))
    };
    let rem_color = track_remainder_color(tokens);
    let slider_key = cx.next_key("slider", &p.label);
    let interactive = !p.disabled && p.on_change.is_some();
    let mut slider = row()
        .key(slider_key)
        .role("slider")
        .h(20.0)
        .items_center()
        .label(&p.label);
    slider = if in_row {
        slider.grow(1.0).min_w(0.0)
    } else {
        slider.w_full()
    };
    if val > 0.001 {
        let fill_grow = if val >= 0.999 { 1.0 } else { val };
        slider = slider.child(el().grow(fill_grow).h(4.0).radius(2.0).fill(fill_color));
    }
    slider = slider.child(
        el().size(thumb, thumb)
            .shrink_by(0.0)
            .radius(thumb * 0.5)
            .fill(if p.disabled {
                tokens.thumb.alpha(0.5)
            } else {
                tokens.thumb
            })
            .box_shadow(thumb_shadow()),
    );
    if val < 0.999 {
        let rem_grow = if val <= 0.001 { 1.0 } else { 1.0 - val };
        slider = slider.child(el().grow(rem_grow).h(4.0).radius(2.0).fill(rem_color));
    }
    if p.disabled {
        slider = slider.disabled(true);
    } else if interactive {
        slider = slider.cursor(Cursor::Pointer);
        if let Some(sink) = cx.on_event
            && let Some(action) = p.on_change
        {
            let sink = Rc::clone(sink);
            slider = slider.on_drag_any(move |drag, _| {
                let phase = if drag.cancelled() {
                    DragPhase::Cancel
                } else {
                    match drag.phase {
                        Phase::Down => DragPhase::Start,
                        Phase::Move => DragPhase::Move,
                        Phase::Up => DragPhase::Commit,
                    }
                };
                let usable = (drag.w - thumb).max(1.0);
                let value = Percent::clamped((drag.x - thumb * 0.5) / usable);
                sink(UiEvent::Change {
                    action,
                    value,
                    phase,
                });
            });
        }
    }
    slider
}

pub(super) fn render_toggle_switch(cx: &mut LowerCtx<'_>, p: &SwitchProps) -> El {
    let tokens = cx.tokens;
    let sw_key = cx.next_key("switch", &p.label);
    let interactive = !p.disabled && p.on_toggle.is_some();
    let (base_alpha, hover_alpha) = match (p.checked, tokens.is_dark) {
        (true, true) => (0.38, 0.46),
        (true, false) => (0.32, 0.40),
        (false, true) => (0.14, 0.20),
        (false, false) => (0.12, 0.18),
    };
    let track_alpha = if p.disabled {
        base_alpha * 0.5
    } else {
        base_alpha
    };
    let track = row()
        .key(sw_key)
        .w(34.0)
        .h(20.0)
        .px(2.0)
        .py(2.0)
        .radius(10.0)
        .items_center()
        .shrink_by(0.0)
        .label(&p.label)
        .fill(tokens.fg.alpha(track_alpha));
    let track = if p.checked {
        track.justify_end()
    } else {
        track.justify_start()
    };
    let thumb_fill = if p.disabled {
        tokens.thumb.alpha(0.45)
    } else {
        tokens.thumb
    };
    let mut sw = track.child(
        el().size(16.0, 16.0)
            .shrink_by(0.0)
            .radius(8.0)
            .fill(thumb_fill)
            .box_shadow(thumb_shadow()),
    );
    if p.disabled {
        sw = sw.disabled(true);
    } else if interactive {
        let anim = hover_anim();
        sw = sw
            .hover(tokens.fg.alpha(hover_alpha))
            .hover_motion(anim, anim)
            .cursor(Cursor::Pointer);
        if let Some(sink) = cx.on_event
            && let Some(action) = p.on_toggle
        {
            let next_checked = !p.checked;
            let sink = Rc::clone(sink);
            sw = sw.on_press(TxHandler::any(move |_| {
                sink(UiEvent::Toggle {
                    action,
                    checked: next_checked,
                });
            }));
        }
    }
    sw
}

pub(super) fn render_icon_button(cx: &mut LowerCtx<'_>, p: &IconButtonProps) -> El {
    let tokens = cx.tokens;
    let btn_key = cx.next_key("icon-btn", &p.label);
    let size = p.size.unwrap_or(DEFAULT_ICON_BUTTON_SIZE);
    let icon_size = p.icon_size.unwrap_or(DEFAULT_ICON_BUTTON_ICON_SIZE);
    let radius = if p.round { size * 0.5 } else { 6.0 };
    let default_tone = if p.active {
        Tone::Fg
    } else {
        Tone::FgSecondary
    };
    let color = resolve_tone(tokens, p.tone.unwrap_or(default_tone));
    let icon_el = cx.render_icon(p.icon, icon_size, color);
    let mut btn = el()
        .key(btn_key)
        .size(size, size)
        .shrink_by(0.0)
        .radius(radius)
        .center()
        .label(&p.label)
        .child(icon_el);
    if p.active {
        btn = btn.fill(tokens.selected);
    }
    if p.on_press.is_some() {
        btn = wire_press(
            apply_interactive_chrome(btn, tokens, p.active),
            cx.on_event,
            p.on_press,
        );
    }
    btn
}

pub(super) fn render_progress_track(cx: &LowerCtx<'_>, p: &ProgressTrack, in_row: bool) -> El {
    let tokens = cx.tokens;
    let val = p.value.value();
    let fill_color = if p.muted {
        tokens.fg_muted
    } else {
        resolve_tone(tokens, p.tone.unwrap_or(Tone::Fg))
    };
    let mut track = row()
        .h(4.0)
        .radius(2.0)
        .fill(track_remainder_color(tokens))
        .clip_rounded(2.0);
    track = match p.width {
        Some(w) => track.w(w).shrink_by(0.0),
        None if in_row => track.grow(1.0).min_w(0.0),
        None => track.w_full(),
    };
    if val >= 0.999 {
        track = track.child(el().w_full().h(4.0).radius(2.0).fill(fill_color));
    } else if val > 0.001 {
        track = track
            .child(el().grow(val).h(4.0).radius(2.0).fill(fill_color))
            .child(el().grow(1.0 - val).h(4.0));
    }
    if let (Some(marker), Some(w)) = (p.marker, p.width) {
        let tick_w = 2.0;
        let tick_h = 10.0;
        let tick_x = (w * marker.value() - tick_w * 0.5).clamp(0.0, (w - tick_w).max(0.0));
        return col()
            .size(w, tick_h)
            .shrink_by(0.0)
            .child(track.absolute(0.0, (tick_h - 4.0) * 0.5))
            .child(
                el().absolute(tick_x, 0.0)
                    .size(tick_w, tick_h)
                    .radius(1.0)
                    .fill(tokens.fg_muted),
            );
    }
    track
}

pub(super) fn render_empty_state(cx: &mut LowerCtx<'_>, p: &EmptyStateProps) -> El {
    let tokens = cx.tokens;
    let icon_el = cx.render_icon(p.icon, 20.0, tokens.fg_muted);
    let mut container = col()
        .w_full()
        .py(16.0)
        .gap(8.0)
        .items_center()
        .child(icon_el)
        .child(
            text(&p.message)
                .w_full()
                .font(TextStyle::new(DEFAULT_LABEL_SIZE, 400.0))
                .color(tokens.fg_secondary)
                .align(Align::Center)
                .wrap(),
        );
    if let Some(ref action) = p.action {
        let btn_key = cx.next_key("empty-action", &action.label);
        let btn = apply_interactive_chrome(
            row()
                .key(btn_key)
                .h(28.0)
                .px(12.0)
                .radius(7.0)
                .items_center()
                .label(&action.label)
                .fill(tokens.selected)
                .child(
                    text(&action.label)
                        .font(TextStyle::new(DEFAULT_LABEL_SIZE, 500.0))
                        .color(tokens.fg)
                        .nowrap(),
                ),
            tokens,
            true,
        );
        container = container.child(wire_press(btn, cx.on_event, Some(action.on_action)));
    }
    container
}

pub(super) fn render_segmented(cx: &mut LowerCtx<'_>, p: &SegmentedProps) -> El {
    let tokens = cx.tokens;
    cx.next_key_joined_into("segmented", &p.options, '|');
    let base_len = cx.key_buf.len();
    let interactive = !p.disabled && p.on_select.is_some();
    let track_bg = tokens.fg.alpha(if tokens.is_dark { 0.08 } else { 0.06 });
    let mut track = row()
        .key(cx.key_buf.as_str())
        .w_full()
        .h(28.0)
        .px(2.0)
        .py(2.0)
        .gap(2.0)
        .radius(8.0)
        .items_center()
        .fill(track_bg)
        .border(1.0, tokens.border_subtle);
    if p.disabled {
        track = track.disabled(true);
    }
    for (idx, option_label) in p.options.iter().enumerate() {
        let selected = idx as u32 == p.selected;
        let text_color = if p.disabled {
            tokens.fg_faint
        } else if selected {
            tokens.fg
        } else {
            tokens.fg_secondary
        };
        cx.key_buf.truncate(base_len);
        let _ok = write!(&mut cx.key_buf, ":{idx}").is_ok();
        let mut seg = row()
            .key(cx.key_buf.as_str())
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .px(6.0)
            .radius(6.0)
            .center()
            .label(option_label)
            .child(
                text(option_label)
                    .font(TextStyle::new(11.5, if selected { 500.0 } else { 400.0 }))
                    .color(text_color)
                    .nowrap()
                    .truncate(),
            );
        if selected {
            seg = seg.fill(tokens.selected).box_shadow(thumb_shadow());
        }
        if p.disabled {
            seg = seg.disabled(true);
        } else if interactive {
            seg = apply_interactive_chrome(seg, tokens, selected);
            if let Some(sink) = cx.on_event
                && let Some(action) = p.on_select
            {
                let sink = Rc::clone(sink);
                let index = idx as u32;
                seg = seg.on_press(TxHandler::any(move |_| {
                    sink(UiEvent::Select { action, index });
                }));
            }
        }
        track = track.child(seg);
    }
    track
}
