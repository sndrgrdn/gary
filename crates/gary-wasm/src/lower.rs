//! Lowers validated WIT [`ui::Tree`] arenas onto real `gary-ui` Tinted Glass Rune elements.

use std::rc::Rc;
use std::sync::Arc;

use gary_ui::{GlassKind, ListRowProps, ThemeTokens};
use rune::{
    Align, Anim, Color, Cursor, Curve, Easing, El, Image, Phase, Pixels, Shadow, SurfaceFit,
    TextStyle, TxHandler, WheelHandler, col, el, row, text,
};

use crate::error::WasmError;
use crate::icons::render_icon;
use crate::slot::gary::plugin::ui;
use crate::tree::{MAX_TREE_DEPTH, ValidatedTree};

/// Callback invoked by Rune interactive controls when a Wasm UI event fires.
pub type UiEventSink = Rc<dyn Fn(ui::UiEvent)>;

/// Resolver mapping an SF Symbol name and logical point size to a native [`Image`].
pub type SymbolResolver = Arc<dyn Fn(&str, f32) -> Option<Image> + Send + Sync>;

/// Optional host-owned assets consulted while lowering a [`ValidatedTree`].
#[derive(Clone, Copy, Default)]
pub struct RenderAssets<'a> {
    pub symbols: Option<&'a SymbolResolver>,
    pub now_playing_artwork: Option<&'a Pixels>,
}

fn hover_anim() -> Anim {
    Curve::tween_proportional(0.1, Easing::EASE_OUT)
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
    render_tree_to_el_with_assets(tokens, tree, None, RenderAssets::default())
}

/// Lowers `tree` into a Rune [`El`] styled with `tokens`, wiring UI events to `on_event` when set.
pub fn render_tree_to_el_interactive(
    tokens: &ThemeTokens,
    tree: &ValidatedTree,
    on_event: Option<UiEventSink>,
) -> Result<El, WasmError> {
    render_tree_to_el_with_assets(tokens, tree, on_event, RenderAssets::default())
}

/// Lowers `tree` into a Rune [`El`] styled with `tokens`, wiring UI events and resolving icons
/// through `symbols` (falling back to cached Lucide SVGs when absent or unresolved).
pub fn render_tree_to_el_with_symbols(
    tokens: &ThemeTokens,
    tree: &ValidatedTree,
    on_event: Option<UiEventSink>,
    symbols: Option<&SymbolResolver>,
) -> Result<El, WasmError> {
    render_tree_to_el_with_assets(
        tokens,
        tree,
        on_event,
        RenderAssets {
            symbols,
            now_playing_artwork: None,
        },
    )
}

/// Lowers `tree` into a Rune [`El`] styled with `tokens`, wiring UI events and host `assets`.
pub fn render_tree_to_el_with_assets(
    tokens: &ThemeTokens,
    tree: &ValidatedTree,
    on_event: Option<UiEventSink>,
    assets: RenderAssets<'_>,
) -> Result<El, WasmError> {
    render_node(tokens, tree, tree.root, 0, false, on_event.as_ref(), assets)
}

fn render_children(
    tokens: &ThemeTokens,
    tree: &ui::Tree,
    ids: &[ui::NodeId],
    depth: usize,
    in_row: bool,
    on_event: Option<&UiEventSink>,
    assets: RenderAssets<'_>,
) -> Result<Vec<El>, WasmError> {
    ids.iter()
        .map(|child| render_node(tokens, tree, *child, depth + 1, in_row, on_event, assets))
        .collect()
}

fn render_opt_node(
    tokens: &ThemeTokens,
    tree: &ui::Tree,
    id: Option<ui::NodeId>,
    depth: usize,
    on_event: Option<&UiEventSink>,
    assets: RenderAssets<'_>,
) -> Result<Option<El>, WasmError> {
    id.map(|nid| render_node(tokens, tree, nid, depth + 1, false, on_event, assets))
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
    in_row: bool,
    on_event: Option<&UiEventSink>,
    assets: RenderAssets<'_>,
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

    let anim = hover_anim();
    let elem = match node {
        ui::Node::BarPill(p) => {
            let children =
                render_children(tokens, tree, &p.children, depth, true, on_event, assets)?;
            let mut pill = row()
                .h(22.0)
                .px(p.px.unwrap_or(7.0))
                .gap(p.gap.unwrap_or(6.0))
                .radius(6.0)
                .items_center()
                .label(&p.label)
                .children(children);
            if p.active {
                pill = pill.fill(tokens.selected);
            }
            if p.on_press.is_some() {
                pill = pill
                    .hover(if p.active {
                        tokens.selected_hover
                    } else {
                        tokens.hover
                    })
                    .press(tokens.press)
                    .hover_motion(anim, anim)
                    .cursor(Cursor::Pointer);
            }
            pill = wire_press(pill, on_event, p.on_press);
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
            let children =
                render_children(tokens, tree, &p.children, depth, false, on_event, assets)?;
            el().px(14.0)
                .py(14.0)
                .child(gary_ui::glass_surface_with_kind(
                    tokens,
                    GlassKind::Popover,
                    p.width,
                    14.0,
                    14.0,
                    14.0,
                    12.0,
                    children,
                ))
        }
        ui::Node::OsdPill(p) => {
            let children =
                render_children(tokens, tree, &p.children, depth, true, on_event, assets)?;
            let content = row().w_full().items_center().gap(12.0).children(children);
            el().px(12.0)
                .py(12.0)
                .child(gary_ui::glass_surface_with_kind(
                    tokens,
                    GlassKind::Popover,
                    p.width,
                    18.0,
                    16.0,
                    10.0,
                    0.0,
                    [content],
                ))
        }
        ui::Node::PanelHeader(p) => {
            let trailing = render_opt_node(tokens, tree, p.trailing, depth, on_event, assets)?
                .or_else(|| {
                    p.subtitle.as_deref().map(|sub| {
                        text(sub)
                            .font(TextStyle::new(11.5, 400.0).features("'tnum' 1"))
                            .color(tokens.fg_muted)
                            .nowrap()
                            .truncate()
                    })
                });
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
                render_icon(ic, 14.0, color, assets.symbols)
            });
            let trailing = render_opt_node(tokens, tree, p.trailing, depth, on_event, assets)?;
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
            let thumb = 10.0;
            let val = crate::clamp_unit(p.value);
            let fill_color = if p.disabled {
                tokens.fg.alpha(0.25)
            } else {
                resolve_tone(tokens, p.tone.or(Some(ui::Tone::Fg)))
            };
            let rem_color = tokens.fg.alpha(if tokens.is_dark { 0.16 } else { 0.14 });
            let slider_key = format!("slider:{}:{}", p.on_change.unwrap_or(0), p.label);
            let mut slider = row().key(slider_key).h(20.0).items_center().label(&p.label);
            slider = if in_row {
                slider.grow(1.0).min_w(0.0)
            } else {
                slider.w_full()
            };
            slider = slider
                .child(
                    el().grow(val.max(0.001))
                        .h(4.0)
                        .radius(2.0)
                        .fill(fill_color),
                )
                .child(
                    el().size(thumb, thumb)
                        .shrink_by(0.0)
                        .radius(thumb * 0.5)
                        .fill(tokens.thumb)
                        .box_shadow(thumb_shadow()),
                )
                .child(
                    el().grow((1.0 - val).max(0.001))
                        .h(4.0)
                        .radius(2.0)
                        .fill(rem_color),
                );
            if !p.disabled {
                slider = slider.cursor(Cursor::Pointer);
                if let Some(sink) = on_event
                    && let Some(action) = p.on_change
                {
                    let sink = Rc::clone(sink);
                    slider = slider.on_drag_any(move |drag, _| {
                        let phase = if drag.cancelled() {
                            ui::DragPhase::Cancel
                        } else {
                            match drag.phase {
                                Phase::Down => ui::DragPhase::Start,
                                Phase::Move => ui::DragPhase::Move,
                                Phase::Up => ui::DragPhase::Commit,
                            }
                        };
                        let usable = (drag.w - thumb).max(1.0);
                        let value = ((drag.x - thumb * 0.5) / usable).clamp(0.0, 1.0);
                        sink(ui::UiEvent::Change(ui::ChangeEvent {
                            action,
                            value,
                            phase,
                        }));
                    });
                }
            }
            slider
        }
        ui::Node::ToggleSwitch(p) => {
            let track_alpha = match (p.checked, tokens.is_dark) {
                (true, true) => 0.38,
                (true, false) => 0.32,
                (false, true) => 0.14,
                (false, false) => 0.12,
            };
            let hover_alpha = match (p.checked, tokens.is_dark) {
                (true, true) => 0.46,
                (true, false) => 0.40,
                (false, true) => 0.20,
                (false, false) => 0.18,
            };
            let track = row()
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
            let mut sw = track.child(
                el().size(16.0, 16.0)
                    .shrink_by(0.0)
                    .radius(8.0)
                    .fill(tokens.thumb)
                    .box_shadow(thumb_shadow()),
            );
            if !p.disabled {
                sw = sw
                    .hover(tokens.fg.alpha(hover_alpha))
                    .hover_motion(anim, anim)
                    .cursor(Cursor::Pointer);
                if let Some(sink) = on_event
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
            }
            sw
        }
        ui::Node::IconButton(p) => {
            let size = p.size.unwrap_or(24.0);
            let icon_size = p.icon_size.unwrap_or(13.0);
            let radius = if p.round { size * 0.5 } else { 6.0 };
            let color = p.tone.map_or(
                if p.active {
                    tokens.fg
                } else {
                    tokens.fg_secondary
                },
                |tone| resolve_tone(tokens, Some(tone)),
            );
            let mut btn = el()
                .size(size, size)
                .shrink_by(0.0)
                .radius(radius)
                .center()
                .label(&p.label)
                .hover(if p.active {
                    tokens.selected_hover
                } else {
                    tokens.hover
                })
                .press(tokens.press)
                .hover_motion(anim, anim)
                .cursor(Cursor::Pointer)
                .child(render_icon(p.icon, icon_size, color, assets.symbols));
            if p.active {
                btn = btn.fill(tokens.selected);
            }
            wire_press(btn, on_event, p.on_press)
        }
        ui::Node::ProgressTrack(p) => {
            let val = crate::clamp_unit(p.value);
            let fill_color = if p.muted {
                tokens.fg_muted
            } else {
                resolve_tone(tokens, p.tone.or(Some(ui::Tone::Fg)))
            };
            let rem_color = tokens.fg.alpha(if tokens.is_dark { 0.16 } else { 0.14 });
            let filled_w = (p.width * val).round();
            row()
                .w(p.width)
                .h(4.0)
                .radius(2.0)
                .fill(rem_color)
                .clip_rounded(2.0)
                .child(el().w(filled_w).h(4.0).radius(2.0).fill(fill_color))
        }
        ui::Node::EmptyState(p) => {
            let mut container = col()
                .w_full()
                .py(16.0)
                .gap(8.0)
                .items_center()
                .child(render_icon(p.icon, 20.0, tokens.fg_muted, assets.symbols))
                .child(gary_ui::empty_state(tokens, &p.message));
            if let Some(ref action_label) = p.action_label {
                let btn = wire_press(
                    row()
                        .h(28.0)
                        .px(12.0)
                        .radius(7.0)
                        .items_center()
                        .fill(tokens.selected)
                        .hover(tokens.selected_hover)
                        .press(tokens.press)
                        .hover_motion(anim, anim)
                        .cursor(Cursor::Pointer)
                        .child(
                            text(action_label)
                                .font(TextStyle::new(12.0, 500.0))
                                .color(tokens.fg)
                                .nowrap(),
                        ),
                    on_event,
                    p.on_action,
                );
                container = container.child(btn);
            }
            container
        }
        ui::Node::NowPlayingArtwork(p) => {
            let r = p.radius.unwrap_or(0.0).max(0.0);
            if let Some(pixels) = assets.now_playing_artwork {
                el().size(p.size, p.size)
                    .shrink_by(0.0)
                    .radius(r)
                    .clip_rounded(r)
                    .border(1.0, tokens.border_subtle)
                    .pixels_fit(pixels, SurfaceFit::Fill)
            } else {
                let well = tokens.fg.alpha(if tokens.is_dark { 0.06 } else { 0.05 });
                el().size(p.size, p.size)
                    .shrink_by(0.0)
                    .radius(r)
                    .center()
                    .fill(well)
                    .border(1.0, tokens.border_subtle)
                    .child(render_icon(
                        ui::Icon::MusicNote,
                        20.0,
                        tokens.fg_muted,
                        assets.symbols,
                    ))
            }
        }
        ui::Node::Segmented(p) => {
            let track_bg = tokens.fg.alpha(if tokens.is_dark { 0.08 } else { 0.06 });
            let mut track = row()
                .w_full()
                .h(28.0)
                .px(2.0)
                .py(2.0)
                .gap(2.0)
                .radius(8.0)
                .items_center()
                .fill(track_bg)
                .border(1.0, tokens.border_subtle);
            for (idx, option_label) in p.options.iter().enumerate() {
                let selected = idx as u32 == p.selected;
                let text_color = if p.disabled {
                    tokens.fg_faint
                } else if selected {
                    tokens.fg
                } else {
                    tokens.fg_secondary
                };
                let mut seg = row()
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
                if !p.disabled {
                    seg = seg
                        .hover(if selected {
                            tokens.selected_hover
                        } else {
                            tokens.hover
                        })
                        .press(tokens.press)
                        .hover_motion(anim, anim)
                        .cursor(Cursor::Pointer);
                    if let Some(sink) = on_event
                        && let Some(action) = p.on_select
                    {
                        let sink = Rc::clone(sink);
                        let index = idx as u32;
                        seg = seg.on_press(TxHandler::any(move |_| {
                            sink(ui::UiEvent::Select(ui::SelectEvent { action, index }));
                        }));
                    }
                }
                track = track.child(seg);
            }
            track
        }
        ui::Node::Symbol(p) => render_icon(
            p.icon,
            p.size.unwrap_or(14.0),
            resolve_tone(tokens, p.tone),
            assets.symbols,
        ),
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
            } else if !in_row && p.truncate {
                lbl = lbl.w_full();
            }
            if p.truncate {
                lbl = lbl.nowrap().truncate();
            }
            lbl
        }
        ui::Node::Row(p) => {
            let needs_full_w = matches!(
                p.justify,
                Some(ui::Justify::Center | ui::Justify::End | ui::Justify::Between)
            ) || p.children.iter().any(|cid| {
                matches!(
                    tree.nodes.get(*cid as usize),
                    Some(ui::Node::Slider(_) | ui::Node::Spacer | ui::Node::Col(_))
                )
            });
            let children =
                render_children(tokens, tree, &p.children, depth, true, on_event, assets)?;
            let r = apply_justify(apply_items(row().gap(p.gap), p.align), p.justify);
            let r = if needs_full_w { r.w_full() } else { r };
            r.children(children)
        }
        ui::Node::Col(p) => {
            let children =
                render_children(tokens, tree, &p.children, depth, false, on_event, assets)?;
            let c = if in_row {
                col().grow(1.0).min_w(0.0).gap(p.gap)
            } else {
                col().w_full().gap(p.gap)
            };
            apply_justify(apply_items(c, p.align), p.justify).children(children)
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

    #[test]
    fn lowers_now_playing_artwork_row_with_truncating_labels() {
        let tokens = ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()));
        let tree = ValidatedTree::parse(ui::Tree {
            nodes: vec![
                ui::Node::NowPlayingArtwork(ui::ArtworkProps {
                    size: 54.0,
                    radius: Some(9.0),
                }),
                ui::Node::Label(ui::LabelProps {
                    text: "A Very Long Track Title That Should Truncate".to_owned(),
                    size: Some(13.0),
                    weight: Some(ui::Weight::Semibold),
                    tone: Some(ui::Tone::Fg),
                    tabular: false,
                    align: None,
                    width: None,
                    truncate: true,
                }),
                ui::Node::Label(ui::LabelProps {
                    text: "Artist Name".to_owned(),
                    size: Some(11.5),
                    weight: Some(ui::Weight::Regular),
                    tone: Some(ui::Tone::FgSecondary),
                    tabular: false,
                    align: None,
                    width: None,
                    truncate: true,
                }),
                ui::Node::Col(ui::StackProps {
                    gap: 3.0,
                    align: None,
                    justify: None,
                    children: vec![1, 2],
                }),
                ui::Node::Row(ui::StackProps {
                    gap: 12.0,
                    align: Some(ui::Align::Center),
                    justify: None,
                    children: vec![0, 3],
                }),
                ui::Node::Popover(ui::PopoverProps {
                    width: 304.0,
                    animate: false,
                    children: vec![4],
                }),
            ],
            root: 5,
        })
        .expect("valid now-playing row tree");
        assert!(render_tree_to_el(&tokens, &tree).is_ok());
    }
}
