//! Lowers validated WIT [`ui::Tree`] arenas onto real `gary-ui` Tinted Glass Rune elements.

use std::rc::Rc;

use gary_ui::{GlassKind, ListRowProps, ThemeTokens};
use rune::{Align, Color, El, TextStyle, TxHandler, WheelHandler, col, el, row, text};

use crate::error::WasmError;
use crate::icons::render_icon;
use crate::slot::gary::plugin::ui;
use crate::slot::{MAX_TREE_DEPTH, ValidatedTree};

/// Callback invoked by Rune interactive controls when a Wasm UI event fires.
pub type UiEventSink = Rc<dyn Fn(ui::UiEvent)>;

fn resolve_tone(tokens: &ThemeTokens, tone: Option<ui::Tone>) -> Color {
    match tone.unwrap_or(ui::Tone::Fg) {
        ui::Tone::Fg => tokens.fg,
        ui::Tone::FgSecondary => tokens.fg_secondary,
        ui::Tone::FgMuted => tokens.fg_muted,
        ui::Tone::FgFaint => tokens.fg_faint,
        ui::Tone::Accent => tokens.accent,
        ui::Tone::Good => tokens.good,
        ui::Tone::Warn => tokens.warn,
        ui::Tone::Bad => tokens.bad,
    }
}

fn map_align(align: Option<ui::Align>) -> Align {
    match align.unwrap_or(ui::Align::Start) {
        ui::Align::Start => Align::Start,
        ui::Align::Center => Align::Center,
        ui::Align::End => Align::End,
    }
}

fn apply_items(elem: El, align: Option<ui::Align>) -> El {
    match align.unwrap_or(ui::Align::Start) {
        ui::Align::Start => elem.items_start(),
        ui::Align::Center => elem.items_center(),
        ui::Align::End => elem.items_end(),
    }
}

fn apply_justify(elem: El, justify: Option<ui::Justify>) -> El {
    match justify.unwrap_or(ui::Justify::Start) {
        ui::Justify::Start => elem.justify_start(),
        ui::Justify::Center => elem.justify_center(),
        ui::Justify::End => elem.justify_end(),
        ui::Justify::Between => elem.justify_between(),
    }
}

fn map_weight(weight: Option<ui::Weight>) -> f32 {
    match weight.unwrap_or(ui::Weight::Regular) {
        ui::Weight::Regular => 400.0,
        ui::Weight::Medium => 500.0,
        ui::Weight::Semibold => 600.0,
    }
}

/// Lowers `tree` into a static (non-interactive) Rune [`El`] styled with `tokens`.
pub fn render_tree_to_el(tokens: &ThemeTokens, tree: &ValidatedTree) -> Result<El, WasmError> {
    render_tree_to_el_interactive(tokens, tree, None)
}

/// Lowers `tree` into a Rune [`El`] styled with `tokens`, wiring UI events to `on_event` when set.
pub fn render_tree_to_el_interactive(
    tokens: &ThemeTokens,
    tree: &ValidatedTree,
    on_event: Option<UiEventSink>,
) -> Result<El, WasmError> {
    render_node(tokens, tree, tree.root, 0, on_event.as_ref())
}

fn render_children(
    tokens: &ThemeTokens,
    tree: &ui::Tree,
    ids: &[ui::NodeId],
    depth: usize,
    on_event: Option<&UiEventSink>,
) -> Result<Vec<El>, WasmError> {
    ids.iter()
        .map(|child| render_node(tokens, tree, *child, depth + 1, on_event))
        .collect()
}

fn render_opt_node(
    tokens: &ThemeTokens,
    tree: &ui::Tree,
    id: Option<ui::NodeId>,
    depth: usize,
    on_event: Option<&UiEventSink>,
) -> Result<Option<El>, WasmError> {
    id.map(|nid| render_node(tokens, tree, nid, depth + 1, on_event))
        .transpose()
}

fn wire_press(elem: El, on_event: Option<&UiEventSink>, action: Option<ui::ActionId>) -> El {
    if let Some(sink) = on_event
        && let Some(action) = action
    {
        let sink = Rc::clone(sink);
        elem.on_press(TxHandler::any(move |_| sink(ui::UiEvent::Press(action))))
    } else {
        elem
    }
}

fn render_node(
    tokens: &ThemeTokens,
    tree: &ui::Tree,
    id: ui::NodeId,
    depth: usize,
    on_event: Option<&UiEventSink>,
) -> Result<El, WasmError> {
    if depth > MAX_TREE_DEPTH {
        return Err(WasmError::InvalidTree(
            "ui tree nesting exceeded depth limit".to_owned(),
        ));
    }
    let Some(node) = tree.nodes.get(id as usize) else {
        return Err(WasmError::InvalidTree(format!(
            "node {id} out of bounds (len={})",
            tree.nodes.len()
        )));
    };

    let elem = match node {
        ui::Node::BarPill(p) => {
            let children = render_children(tokens, tree, &p.children, depth, on_event)?;
            let bg = if p.active {
                tokens.selected
            } else {
                tokens.surface_top
            };
            let mut pill = wire_press(
                row()
                    .h(26.0)
                    .px(p.px.unwrap_or(8.0))
                    .gap(p.gap.unwrap_or(5.0))
                    .radius(7.0)
                    .items_center()
                    .fill(bg)
                    .border(1.0, tokens.border)
                    .children(children),
                on_event,
                p.on_press,
            );
            if let Some(sink) = on_event {
                if let Some(action) = p.on_middle_press {
                    let sink = Rc::clone(sink);
                    pill = pill.on_middle_press(TxHandler::any(move |_| {
                        sink(ui::UiEvent::MiddlePress(action));
                    }));
                }
                if let Some(action) = p.on_scroll {
                    let sink = Rc::clone(sink);
                    pill = pill.on_wheel_handler(WheelHandler::any(move |ev, _| {
                        sink(ui::UiEvent::Scroll(ui::ScrollEvent { action, dy: ev.dy }));
                        true
                    }));
                }
            }
            pill
        }
        ui::Node::Popover(p) => {
            let children = render_children(tokens, tree, &p.children, depth, on_event)?;
            gary_ui::glass_surface_with_kind(
                tokens,
                GlassKind::Popover,
                p.width,
                12.0,
                14.0,
                12.0,
                10.0,
                children,
            )
        }
        ui::Node::OsdPill(p) => {
            let children = render_children(tokens, tree, &p.children, depth, on_event)?;
            let content = row().w_full().items_center().gap(10.0).children(children);
            gary_ui::glass_surface_with_kind(
                tokens,
                GlassKind::Glass,
                p.width,
                14.0,
                14.0,
                10.0,
                0.0,
                [content],
            )
        }
        ui::Node::PanelHeader(p) => {
            let trailing = render_opt_node(tokens, tree, p.trailing, depth, on_event)?;
            gary_ui::panel_header(tokens, &p.title, trailing)
        }
        ui::Node::SectionLabel(s) => gary_ui::section_label(tokens, s),
        ui::Node::Hairline => gary_ui::hairline(tokens),
        ui::Node::ListRow(p) => {
            let icon = p.icon.map(|ic| {
                let color = if p.selected {
                    tokens.fg
                } else {
                    resolve_tone(tokens, p.icon_tone.or(Some(ui::Tone::FgSecondary)))
                };
                render_icon(ic, 14.0, color)
            });
            let trailing = render_opt_node(tokens, tree, p.trailing, depth, on_event)?;
            let row_el = gary_ui::list_row(
                tokens,
                ListRowProps {
                    label: &p.label,
                    icon,
                    meta: p.meta.as_deref(),
                    trailing,
                    selected: p.selected,
                    disabled: p.disabled,
                    key: None,
                },
            );
            if p.disabled {
                row_el
            } else {
                wire_press(row_el, on_event, p.on_press)
            }
        }
        ui::Node::Slider(p) => {
            let val = crate::clamp_unit(p.value);
            let fill_color = if p.disabled {
                tokens.fg_faint
            } else {
                resolve_tone(tokens, p.tone.or(Some(ui::Tone::Accent)))
            };
            let mut slider = row()
                .w_full()
                .h(18.0)
                .items_center()
                .child(
                    el().grow(val.max(0.001))
                        .h(4.0)
                        .radius(2.0)
                        .fill(fill_color),
                )
                .child(
                    el().size(12.0, 12.0)
                        .shrink_by(0.0)
                        .radius(6.0)
                        .fill(tokens.thumb)
                        .border(1.0, tokens.border),
                )
                .child(
                    el().grow((1.0 - val).max(0.001))
                        .h(4.0)
                        .radius(2.0)
                        .fill(tokens.hover),
                );
            if !p.disabled
                && let Some(sink) = on_event
                && let Some(action) = p.on_change
            {
                let sink = Rc::clone(sink);
                slider = slider.on_drag_any(move |drag, _| {
                    if !drag.cancelled() && drag.w > 0.0 {
                        let value = (drag.x / drag.w).clamp(0.0, 1.0);
                        sink(ui::UiEvent::Change(ui::ChangeEvent { action, value }));
                    }
                });
            }
            slider
        }
        ui::Node::ToggleSwitch(p) => {
            let track = row()
                .w(32.0)
                .h(18.0)
                .px(2.0)
                .radius(9.0)
                .items_center()
                .fill(if p.checked {
                    tokens.accent
                } else {
                    tokens.hover
                });
            let track = if p.checked {
                track.justify_end()
            } else {
                track.justify_start()
            };
            let mut sw = track.child(el().size(14.0, 14.0).radius(7.0).fill(tokens.thumb));
            if !p.disabled
                && let Some(sink) = on_event
                && let Some(action) = p.on_toggle
            {
                let next_checked = !p.checked;
                let sink = Rc::clone(sink);
                sw = sw.on_press(TxHandler::any(move |_| {
                    sink(ui::UiEvent::Toggle(ui::ToggleEvent {
                        action,
                        checked: next_checked,
                    }));
                }));
            }
            sw
        }
        ui::Node::IconButton(p) => {
            let color = resolve_tone(tokens, p.tone.or(Some(ui::Tone::FgSecondary)));
            let btn = el()
                .size(24.0, 24.0)
                .radius(6.0)
                .center()
                .fill(if p.active {
                    tokens.selected
                } else {
                    Color::TRANSPARENT
                })
                .child(render_icon(p.icon, 13.0, color));
            wire_press(btn, on_event, p.on_press)
        }
        ui::Node::ProgressTrack(p) => {
            let val = crate::clamp_unit(p.value);
            let fill_color = if p.muted {
                tokens.fg_muted
            } else {
                resolve_tone(tokens, p.tone.or(Some(ui::Tone::Accent)))
            };
            let filled_w = (p.width * val).round();
            row()
                .w(p.width)
                .h(4.0)
                .radius(2.0)
                .fill(tokens.hover)
                .clip_rounded(2.0)
                .child(el().w(filled_w).h(4.0).radius(2.0).fill(fill_color))
        }
        ui::Node::EmptyState(p) => {
            let mut container = col()
                .w_full()
                .py(14.0)
                .gap(8.0)
                .items_center()
                .child(render_icon(p.icon, 20.0, tokens.fg_muted))
                .child(gary_ui::empty_state(tokens, &p.message));
            if let Some(ref action_label) = p.action_label {
                let btn = wire_press(
                    el().px(10.0)
                        .py(4.0)
                        .radius(6.0)
                        .fill(tokens.hover)
                        .border(1.0, tokens.border_subtle)
                        .child(
                            text(action_label)
                                .font(TextStyle::new(11.5, 500.0))
                                .color(tokens.fg),
                        ),
                    on_event,
                    p.on_action,
                );
                container = container.child(btn);
            }
            container
        }
        ui::Node::Symbol(p) => {
            render_icon(p.icon, p.size.unwrap_or(14.0), resolve_tone(tokens, p.tone))
        }
        ui::Node::Label(p) => {
            let mut style = TextStyle::new(p.size.unwrap_or(12.0), map_weight(p.weight));
            if p.tabular {
                style = style.features("'tnum' 1");
            }
            let mut lbl = text(&p.text)
                .font(style)
                .color(resolve_tone(tokens, p.tone))
                .align(map_align(p.align));
            if let Some(w) = p.width {
                lbl = lbl.w(w);
            }
            if p.truncate {
                lbl = lbl.nowrap().truncate();
            }
            lbl
        }
        ui::Node::Row(p) => {
            let children = render_children(tokens, tree, &p.children, depth, on_event)?;
            let r = apply_justify(apply_items(row().gap(p.gap), p.align), p.justify);
            let r = if matches!(p.justify, Some(ui::Justify::Between)) {
                r.w_full()
            } else {
                r
            };
            r.children(children)
        }
        ui::Node::Col(p) => {
            let children = render_children(tokens, tree, &p.children, depth, on_event)?;
            apply_justify(apply_items(col().w_full().gap(p.gap), p.align), p.justify)
                .children(children)
        }
        ui::Node::Spacer => el().grow(1.0),
    };
    Ok(elem)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gary_config::{Palette, Theme};

    #[test]
    fn lowers_valid_popover_and_rejects_out_of_bounds_node() {
        let tokens = ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()));
        let valid = ValidatedTree::parse(ui::Tree {
            nodes: vec![
                ui::Node::PanelHeader(ui::PanelHeaderProps {
                    title: "Sound".to_owned(),
                    subtitle: None,
                    trailing: None,
                }),
                ui::Node::Slider(ui::SliderProps {
                    value: 0.5,
                    label: "Volume".to_owned(),
                    disabled: false,
                    tone: None,
                    on_change: None,
                }),
                ui::Node::Popover(ui::PopoverProps {
                    width: 304.0,
                    animate: false,
                    children: vec![0, 1],
                }),
            ],
            root: 2,
        })
        .expect("valid tree");
        assert!(render_tree_to_el(&tokens, &valid).is_ok());

        let invalid = ui::Tree {
            nodes: vec![ui::Node::Hairline],
            root: 99,
        };
        assert!(matches!(
            ValidatedTree::parse(invalid),
            Err(WasmError::InvalidTree(_))
        ));
    }
}
