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
    Align, Anim, Color, Cursor, El, GesturePhase, Phase, Shadow, TextStyle, TxHandler, WheelEvent,
    WheelHandler, col, el, row, text,
};

use super::{
    DEFAULT_BAR_PILL_GAP, DEFAULT_BAR_PILL_PX, DEFAULT_ICON_BUTTON_ICON_SIZE,
    DEFAULT_ICON_BUTTON_SIZE, DEFAULT_LABEL_SIZE, LowerCtx, apply_interactive_chrome,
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
        .radius(5.0)
        .items_center()
        .justify_center()
        .label(&p.label)
        .children(children);
    let active = p.active || cx.panel_open;
    if active {
        pill = pill.fill(tokens.selected).border(1.0, tokens.border_subtle);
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
        slider = slider.child(el().grow(fill_grow).h(3.0).radius(1.5).fill(fill_color));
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
            .border(1.0, Color::srgba_u8(0, 0, 0, 32))
            .box_shadow(thumb_shadow()),
    );
    if val < 0.999 {
        let rem_grow = if val <= 0.001 { 1.0 } else { 1.0 - val };
        slider = slider.child(el().grow(rem_grow).h(3.0).radius(1.5).fill(rem_color));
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
    cx.next_key_into("switch", &p.label);
    let sw_key = cx.key_buf.clone();
    cx.key_buf.push_str(":thumb");
    let thumb_key = cx.key_buf.as_str();
    let interactive = !p.disabled && p.on_toggle.is_some();
    let track_fill = if p.checked {
        if p.disabled {
            tokens.accent.alpha(0.45)
        } else {
            tokens.accent
        }
    } else {
        let alpha = if tokens.is_dark { 0.14 } else { 0.12 };
        tokens
            .fg
            .alpha(if p.disabled { alpha * 0.5 } else { alpha })
    };
    let hover_fill = if p.checked {
        tokens.accent.alpha(0.92)
    } else {
        tokens.fg.alpha(if tokens.is_dark { 0.20 } else { 0.18 })
    };
    let mut track = row()
        .key(sw_key)
        .w(32.0)
        .h(18.0)
        .px(2.0)
        .py(2.0)
        .radius(9.0)
        .items_center()
        .shrink_by(0.0)
        .label(&p.label)
        .fill(track_fill);
    if !p.checked {
        track = track.border(1.0, tokens.border_subtle);
    }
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
        el().key(thumb_key)
            .size(14.0, 14.0)
            .shrink_by(0.0)
            .radius(7.0)
            .fill(thumb_fill)
            .box_shadow(thumb_shadow())
            .frame_motion(gary_ui::control_slide_anim()),
    );
    if p.disabled {
        sw = sw.disabled(true);
    } else if interactive {
        sw = sw
            .hover(hover_fill)
            .hover_motion(Anim::INSTANT, gary_ui::hover_exit_anim())
            .press_scale(0.95)
            .press_motion(gary_ui::press_down_anim(), gary_ui::press_up_anim())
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
        .h(3.0)
        .radius(1.5)
        .fill(track_remainder_color(tokens))
        .clip_rounded(1.5);
    track = match p.width {
        Some(w) => track.w(w).shrink_by(0.0),
        None if in_row => track.grow(1.0).min_w(0.0),
        None => track.w_full(),
    };
    if val >= 0.999 {
        track = track.child(el().w_full().h(3.0).radius(1.5).fill(fill_color));
    } else if val > 0.001 {
        track = track
            .child(el().grow(val).h(3.0).radius(1.5).fill(fill_color))
            .child(el().grow(1.0 - val).h(3.0));
    }
    if let (Some(marker), Some(w)) = (p.marker, p.width) {
        let tick_w = 2.0;
        let tick_h = 10.0;
        let tick_x = (w * marker.value() - tick_w * 0.5).clamp(0.0, (w - tick_w).max(0.0));
        return col()
            .size(w, tick_h)
            .shrink_by(0.0)
            .child(track.absolute(0.0, (tick_h - 3.0) * 0.5))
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
    cx.key_buf.push_str(":pill");
    let matched_pill_id = cx.key_buf.clone();
    cx.key_buf.truncate(base_len);
    let interactive = !p.disabled && p.on_select.is_some();
    let track_bg = if tokens.is_dark {
        Color::srgba_u8(0, 0, 0, 88)
    } else {
        tokens.fg.alpha(0.055)
    };
    let mut track = row()
        .key(cx.key_buf.as_str())
        .w_full()
        .h(28.0)
        .px(2.0)
        .py(2.0)
        .gap(2.0)
        .radius(7.0)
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
        let seg_key = cx.key_buf.clone();
        let mut seg = el()
            .key(seg_key)
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .radius(5.0)
            .label(option_label);
        if selected {
            cx.key_buf.truncate(base_len);
            let _ok = write!(&mut cx.key_buf, ":pill:{idx}").is_ok();
            seg = seg.child(
                el().key(cx.key_buf.as_str())
                    .matched(matched_pill_id.as_str())
                    .matched_in_place()
                    .matched_motion(gary_ui::control_slide_anim())
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .radius(5.0)
                    .fill(tokens.surface_elevated)
                    .border(
                        1.0,
                        if tokens.is_dark {
                            tokens.border
                        } else {
                            tokens.border_subtle
                        },
                    )
                    .box_shadow(thumb_shadow()),
            );
        }
        seg = seg.child(
            el().w_full().h_full().px(6.0).center().child(
                text(option_label)
                    .font(TextStyle::new(11.5, if selected { 500.0 } else { 400.0 }))
                    .color(text_color)
                    .nowrap()
                    .truncate(),
            ),
        );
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

#[cfg(test)]
mod tests {
    use gary_config::{Palette, Theme};
    use gary_plugin_sdk::ui::{PanelProps, SegmentedProps, SwitchProps, UiNode};
    use gary_ui::ThemeTokens;
    use tear_pbt::prelude::*;

    use crate::ui_lower::{RenderOptions, render_tree_to_el};

    #[tear_pbt::test]
    fn segmented_and_switch_lower_with_valid_non_empty_bounds() {
        let g = gens::tuple((gens::bool(), gens::u32_range(0..=2), gens::bool()));
        property(g, |_cx, (is_light, selected, checked)| {
            let palette = if is_light {
                Palette::parse_toml(
                    "background = \"#f5f6f8\"\nforeground = \"#14151a\"\naccent = \"#5e6ad2\"\n",
                )
                .unwrap_or_default()
            } else {
                Palette::default()
            };
            let tokens = ThemeTokens::from_theme(&Theme::from_palette(&palette));
            let tree = UiNode::Panel(PanelProps {
                width: 280.0,
                children: vec![
                    UiNode::Segmented(SegmentedProps {
                        options: vec!["Off".into(), "1 hour".into(), "Indefinite".into()],
                        selected,
                        disabled: false,
                        on_select: Some(1),
                    }),
                    UiNode::ToggleSwitch(SwitchProps {
                        checked,
                        label: "Power".into(),
                        disabled: false,
                        on_toggle: Some(2),
                    }),
                ],
            });

            let mut rt = rune::Runtime::new(
                (tokens, tree),
                |(tokens, tree), _cx| render_tree_to_el(tokens, tree, RenderOptions::new()),
                (320.0, 140.0),
                rune::Env::new(true, 1.0),
            );
            rt.settle_all();
            let _ = rt.frame(0.0);

            let els = rt.elements();
            let pill_key = format!("segmented:Off|1 hour|Indefinite:0:pill:{selected}");
            let pill = els
                .iter()
                .find(|e| e.key.as_deref() == Some(pill_key.as_str()));
            prop_assert!(pill.is_some(), "missing matched pill {pill_key}");
            if let Some(p) = pill {
                prop_assert!(p.rect[2] > 40.0 && p.rect[3] >= 20.0);
            }
            let thumb = els
                .iter()
                .find(|e| e.key.as_deref() == Some("switch:Power:0:thumb"));
            prop_assert!(thumb.is_some(), "missing switch thumb");
            if let Some(t) = thumb {
                prop_assert!((t.rect[2] - 14.0).abs() <= 0.5 && (t.rect[3] - 14.0).abs() <= 0.5);
            }
        })
        .check();
    }
}
