//! Lowers validated WIT [`ui::Tree`] arenas onto real `gary-ui` Tinted Glass Rune elements.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use gary_ui::{GlassKind, ListRowProps, ThemeTokens};
use rune::{
    Align, Anim, Color, Cursor, Curve, Easing, El, GesturePhase, Image, Phase, Pixels, ScrollSpec,
    Shadow, SurfaceFit, TextStyle, TxHandler, WheelEvent, WheelHandler, col, el, row, text,
};

use crate::icons::render_icon;
use crate::slot::gary::plugin::ui;
use crate::tree::{MAX_TREE_DEPTH, ValidatedTree};

const PIXEL_SCROLL_THRESHOLD: f32 = 12.0;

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

/// Callbacks and host-owned assets passed to [`render_tree_to_el`].
#[derive(Clone, Default)]
pub struct RenderOptions<'a> {
    pub on_event: Option<UiEventSink>,
    pub assets: RenderAssets<'a>,
}

impl<'a> RenderOptions<'a> {
    /// Creates default static render options with no event sink or assets.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Attaches a UI event sink for interactive controls.
    #[must_use]
    pub fn with_on_event(mut self, on_event: Option<UiEventSink>) -> Self {
        self.on_event = on_event;
        self
    }

    /// Attaches host-owned assets (SF Symbol resolver and album artwork).
    #[must_use]
    pub fn with_assets(mut self, assets: RenderAssets<'a>) -> Self {
        self.assets = assets;
        self
    }

    /// Attaches an SF Symbol resolver while keeping other options unchanged.
    #[must_use]
    pub fn with_symbols(mut self, symbols: Option<&'a SymbolResolver>) -> Self {
        self.assets.symbols = symbols;
        self
    }
}

#[derive(Default)]
struct ScrollAccumulator {
    pending_dy: f32,
}

impl ScrollAccumulator {
    fn push(&mut self, ev: &WheelEvent) -> Option<f32> {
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

struct LowerCtx<'a> {
    tokens: &'a ThemeTokens,
    tree: &'a ui::Tree,
    on_event: Option<&'a UiEventSink>,
    assets: RenderAssets<'a>,
    control_counts: BTreeMap<(&'static str, String), usize>,
}

impl LowerCtx<'_> {
    fn next_key(&mut self, kind: &'static str, identity: &str) -> String {
        let count = self
            .control_counts
            .entry((kind, identity.to_owned()))
            .or_insert(0);
        let occ = *count;
        *count = occ.saturating_add(1);
        format!("{kind}:{identity}:{occ}")
    }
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

/// Lowers a validated [`ValidatedTree`] into a Rune [`El`] styled with `tokens`.
#[must_use]
pub fn render_tree_to_el(
    tokens: &ThemeTokens,
    tree: &ValidatedTree,
    opts: RenderOptions<'_>,
) -> El {
    let mut cx = LowerCtx {
        tokens,
        tree,
        on_event: opts.on_event.as_ref(),
        assets: opts.assets,
        control_counts: BTreeMap::new(),
    };
    render_node(&mut cx, tree.root, 0, false)
}

fn render_children(
    cx: &mut LowerCtx<'_>,
    ids: &[ui::NodeId],
    depth: usize,
    in_row: bool,
) -> Vec<El> {
    ids.iter()
        .map(|&child| render_node(cx, child, depth + 1, in_row))
        .collect()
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

fn row_needs_full_width(tree: &ui::Tree, props: &ui::StackProps, depth: usize) -> bool {
    if depth > MAX_TREE_DEPTH {
        return false;
    }
    if matches!(
        props.justify,
        Some(ui::Justify::Center | ui::Justify::End | ui::Justify::Between)
    ) {
        return true;
    }
    props
        .children
        .iter()
        .any(|&cid| match tree.nodes.get(cid as usize) {
            Some(
                ui::Node::Slider(_)
                | ui::Node::Spacer
                | ui::Node::Col(_)
                | ui::Node::ListRow(_)
                | ui::Node::Segmented(_)
                | ui::Node::Hairline
                | ui::Node::ProgressTrack(_),
            ) => true,
            Some(ui::Node::Label(l)) => l.truncate,
            Some(ui::Node::Row(nested)) => row_needs_full_width(tree, nested, depth + 1),
            _ => false,
        })
}

fn render_node(cx: &mut LowerCtx<'_>, id: ui::NodeId, depth: usize, in_row: bool) -> El {
    if depth > MAX_TREE_DEPTH {
        return el();
    }
    let Some(node) = cx.tree.nodes.get(id as usize) else {
        return el();
    };

    let tokens = cx.tokens;
    let anim = hover_anim();
    match node {
        ui::Node::BarPill(p) => {
            let pill_key = cx.next_key("bar-pill", &p.label);
            let children = render_children(cx, &p.children, depth, true);
            let mut pill = row()
                .key(pill_key)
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
            pill = wire_press(pill, cx.on_event, p.on_press);
            if let Some(sink) = cx.on_event {
                if let Some(action) = p.on_middle_press {
                    let sink = Rc::clone(sink);
                    pill = pill.on_middle_press(TxHandler::any(move |_| {
                        sink(ui::UiEvent::MiddlePress(action));
                    }));
                }
                if let Some(action) = p.on_scroll {
                    let sink = Rc::clone(sink);
                    let acc = Rc::new(RefCell::new(ScrollAccumulator::default()));
                    pill = pill.on_wheel_handler(WheelHandler::any(move |ev, _| {
                        if let Some(dy) = acc.borrow_mut().push(&ev) {
                            sink(ui::UiEvent::Scroll(ui::ScrollEvent { action, dy }));
                        }
                        true
                    }));
                }
            }
            pill
        }
        ui::Node::Popover(p) => {
            let children = render_children(cx, &p.children, depth, false);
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
            let children = render_children(cx, &p.children, depth, true);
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
            let trailing = match &p.trailing {
                Some(ui::PanelTrailing::Subtitle(sub)) => Some(
                    text(sub)
                        .font(TextStyle::new(11.5, 400.0).features("'tnum' 1"))
                        .color(tokens.fg_muted)
                        .nowrap()
                        .truncate(),
                ),
                Some(ui::PanelTrailing::Node(nid)) => Some(render_node(cx, *nid, depth + 1, false)),
                None => None,
            };
            gary_ui::panel_header(tokens, &p.title, trailing)
        }
        ui::Node::SectionLabel(s) => gary_ui::section_label(tokens, s),
        ui::Node::Hairline => gary_ui::hairline(tokens),
        ui::Node::ListRow(p) => {
            let row_key = cx.next_key("list-row", &p.label);
            let icon = p.icon.map(|ic| {
                let color = if p.selected {
                    tokens.fg
                } else {
                    resolve_tone(tokens, p.icon_tone.or(Some(ui::Tone::FgSecondary)))
                };
                render_icon(ic, 14.0, color, cx.assets.symbols)
            });
            let trailing = p.trailing.map(|nid| render_node(cx, nid, depth + 1, false));
            let interactive = !p.disabled && p.on_press.is_some();
            let row_el = gary_ui::list_row_with_interactive(
                tokens,
                ListRowProps {
                    label: &p.label,
                    icon,
                    meta: p.meta.as_deref(),
                    trailing,
                    selected: p.selected,
                    disabled: p.disabled,
                    key: Some(&row_key),
                },
                interactive,
            );
            if interactive {
                wire_press(row_el, cx.on_event, p.on_press)
            } else {
                row_el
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
            let sw_key = cx.next_key("switch", &p.label);
            let interactive = !p.disabled && p.on_toggle.is_some();
            let base_alpha = match (p.checked, tokens.is_dark) {
                (true, true) => 0.38,
                (true, false) => 0.32,
                (false, true) => 0.14,
                (false, false) => 0.12,
            };
            let track_alpha = if p.disabled {
                base_alpha * 0.5
            } else {
                base_alpha
            };
            let hover_alpha = match (p.checked, tokens.is_dark) {
                (true, true) => 0.46,
                (true, false) => 0.40,
                (false, true) => 0.20,
                (false, false) => 0.18,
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
            let btn_key = cx.next_key("icon-btn", &p.label);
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
                .key(btn_key)
                .size(size, size)
                .shrink_by(0.0)
                .radius(radius)
                .center()
                .label(&p.label)
                .child(render_icon(p.icon, icon_size, color, cx.assets.symbols));
            if p.active {
                btn = btn.fill(tokens.selected);
            }
            if p.on_press.is_some() {
                btn = btn
                    .hover(if p.active {
                        tokens.selected_hover
                    } else {
                        tokens.hover
                    })
                    .press(tokens.press)
                    .hover_motion(anim, anim)
                    .cursor(Cursor::Pointer);
                btn = wire_press(btn, cx.on_event, p.on_press);
            }
            btn
        }
        ui::Node::ProgressTrack(p) => {
            let val = crate::clamp_unit(p.value);
            let fill_color = if p.muted {
                tokens.fg_muted
            } else {
                resolve_tone(tokens, p.tone.or(Some(ui::Tone::Fg)))
            };
            let rem_color = tokens.fg.alpha(if tokens.is_dark { 0.16 } else { 0.14 });
            let mut track = row().h(4.0).radius(2.0).fill(rem_color).clip_rounded(2.0);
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
            track
        }
        ui::Node::EmptyState(p) => {
            let mut container = col()
                .w_full()
                .py(16.0)
                .gap(8.0)
                .items_center()
                .child(render_icon(
                    p.icon,
                    20.0,
                    tokens.fg_muted,
                    cx.assets.symbols,
                ))
                .child(
                    text(&p.message)
                        .w_full()
                        .font(TextStyle::new(12.0, 400.0))
                        .color(tokens.fg_secondary)
                        .align(Align::Center)
                        .wrap(),
                );
            if let Some(ref action) = p.action {
                let btn_key = cx.next_key("empty-action", &action.label);
                let btn = wire_press(
                    row()
                        .key(btn_key)
                        .h(28.0)
                        .px(12.0)
                        .radius(7.0)
                        .items_center()
                        .label(&action.label)
                        .fill(tokens.selected)
                        .hover(tokens.selected_hover)
                        .press(tokens.press)
                        .hover_motion(anim, anim)
                        .cursor(Cursor::Pointer)
                        .child(
                            text(&action.label)
                                .font(TextStyle::new(12.0, 500.0))
                                .color(tokens.fg)
                                .nowrap(),
                        ),
                    cx.on_event,
                    Some(action.on_action),
                );
                container = container.child(btn);
            }
            container
        }
        ui::Node::NowPlayingArtwork(p) => {
            let r = p.radius.unwrap_or(0.0).max(0.0);
            if let Some(pixels) = cx.assets.now_playing_artwork {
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
                        cx.assets.symbols,
                    ))
            }
        }
        ui::Node::Segmented(p) => {
            let group_id = p.options.join("|");
            let group_key = cx.next_key("segmented", &group_id);
            let interactive = !p.disabled && p.on_select.is_some();
            let track_bg = tokens.fg.alpha(if tokens.is_dark { 0.08 } else { 0.06 });
            let mut track = row()
                .key(group_key.clone())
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
                let mut seg = row()
                    .key(format!("{group_key}:{idx}"))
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
                    seg = seg
                        .hover(if selected {
                            tokens.selected_hover
                        } else {
                            tokens.hover
                        })
                        .press(tokens.press)
                        .hover_motion(anim, anim)
                        .cursor(Cursor::Pointer);
                    if let Some(sink) = cx.on_event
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
            cx.assets.symbols,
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
            } else if let Some(mw) = p.max_width {
                lbl = lbl.max_w(mw);
            } else if !in_row {
                lbl = lbl.w_full();
            }
            if p.truncate {
                lbl = lbl.nowrap().truncate();
                if in_row && p.width.is_none() && p.max_width.is_none() {
                    lbl = lbl.min_w(0.0);
                }
            } else if !in_row && p.width.is_none() {
                lbl = lbl.wrap();
            }
            lbl
        }
        ui::Node::Row(p) => {
            let needs_full_w = row_needs_full_width(cx.tree, p, depth);
            let children = render_children(cx, &p.children, depth, true);
            let r = apply_justify(apply_items(row().gap(p.gap), p.align), p.justify);
            let r = if needs_full_w {
                if in_row {
                    r.grow(1.0).min_w(0.0)
                } else {
                    r.w_full()
                }
            } else {
                r
            };
            r.children(children)
        }
        ui::Node::Col(p) => {
            let children = render_children(cx, &p.children, depth, false);
            let mut c = if in_row {
                col().grow(1.0).min_w(0.0).gap(p.gap)
            } else {
                col().w_full().gap(p.gap)
            };
            if let Some(max_h) = p.max_height {
                c = c.max_h(max_h).scroll(ScrollSpec::default());
            }
            apply_justify(apply_items(c, p.align), p.justify).children(children)
        }
        ui::Node::Spacer => el().grow(1.0),
    }
}

#[cfg(test)]
mod tests {
    use gary_config::{Palette, Theme};
    use rune::{Cx, Env, Runtime};

    use super::*;

    fn layout_elements(elem: El, size: (f32, f32)) -> Vec<rune::ElementInfo> {
        let mut rt = Runtime::new(
            elem,
            |s: &El, _: &mut Cx<El>| s.clone(),
            size,
            Env::new(true, 1.0),
        );
        let _ = rt.step_headless(0.0);
        rt.elements().to_vec()
    }

    #[test]
    fn lowers_valid_popover_and_stable_slider_keys_without_action_id() {
        let tokens = ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()));
        let make_tree = |action_id: u32, value: f32| {
            ValidatedTree::parse(ui::Tree {
                nodes: vec![
                    ui::Node::PanelHeader(ui::PanelHeaderProps {
                        title: "Sound".to_owned(),
                        trailing: Some(ui::PanelTrailing::Subtitle("50%".to_owned())),
                    }),
                    ui::Node::Slider(ui::SliderProps {
                        value,
                        label: "Volume".to_owned(),
                        disabled: false,
                        tone: None,
                        on_change: Some(action_id),
                    }),
                    ui::Node::Popover(ui::PopoverProps {
                        width: 304.0,
                        children: vec![0, 1],
                    }),
                ],
                root: 2,
            })
            .expect("valid tree")
        };

        let els_a = layout_elements(
            render_tree_to_el(&tokens, &make_tree(10, 0.5), RenderOptions::default()),
            (360.0, 200.0),
        );
        let els_b = layout_elements(
            render_tree_to_el(&tokens, &make_tree(999, 0.0), RenderOptions::default()),
            (360.0, 200.0),
        );
        let slider_a = els_a
            .iter()
            .find(|e| e.role == "slider")
            .expect("slider element with role");
        let slider_b = els_b
            .iter()
            .find(|e| e.role == "slider")
            .expect("slider element with role");
        assert_eq!(slider_a.key.as_deref(), Some("slider:Volume:0"));
        assert_eq!(slider_a.key, slider_b.key);
    }

    #[test]
    fn now_playing_row_col_truncating_label_constrains_layout_width() {
        let tokens = ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()));
        let long_title = "A Very Long Track Title That Must Truncate Within The Popover Bounds Without Overflowing";
        let tree = ValidatedTree::parse(ui::Tree {
            nodes: vec![
                ui::Node::NowPlayingArtwork(ui::ArtworkProps {
                    size: 54.0,
                    radius: Some(9.0),
                }),
                ui::Node::Label(ui::LabelProps {
                    text: long_title.to_owned(),
                    size: Some(13.0),
                    weight: Some(ui::Weight::Semibold),
                    tone: Some(ui::Tone::Fg),
                    tabular: false,
                    align: None,
                    width: None,
                    max_width: None,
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
                    max_width: None,
                    truncate: true,
                }),
                ui::Node::Col(ui::ColProps {
                    gap: 3.0,
                    align: None,
                    justify: None,
                    max_height: None,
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
                    children: vec![4],
                }),
            ],
            root: 5,
        })
        .expect("valid now-playing row tree");

        let els = layout_elements(
            render_tree_to_el(&tokens, &tree, RenderOptions::default()),
            (400.0, 200.0),
        );
        let title_el = els
            .iter()
            .find(|e| e.text.as_deref() == Some(long_title))
            .expect("title label laid out");
        // Popover width 304 - 2*14 padding = 276 content width; minus 54 artwork - 12 gap = 210.
        assert!(
            title_el.rect[2] > 50.0 && title_el.rect[2] <= 212.0,
            "truncating title inside Row -> Col must stay within 210pt, got rect={:?}",
            title_el.rect
        );
    }

    #[test]
    fn scroll_accumulator_ignores_ended_cancelled_and_batches_pixel_deltas() {
        let mut acc = ScrollAccumulator::default();
        let mut ev = WheelEvent::default();
        ev.precise = true;
        ev.phase = GesturePhase::Moved;
        ev.dy = 4.0;
        assert_eq!(acc.push(&ev), None);
        assert_eq!(acc.push(&ev), None);
        assert_eq!(acc.push(&ev), Some(12.0));

        // Ended clears residual without emitting.
        ev.dy = 5.0;
        assert_eq!(acc.push(&ev), None);
        ev.phase = GesturePhase::Ended;
        assert_eq!(acc.push(&ev), None);

        // Cancelled clears residual without emitting.
        ev.phase = GesturePhase::Moved;
        ev.dy = 6.0;
        assert_eq!(acc.push(&ev), None);
        ev.cancelled = true;
        assert_eq!(acc.push(&ev), None);

        // Discrete mouse wheel notch emits immediately.
        let mut notch_ev = WheelEvent::default();
        notch_ev.precise = false;
        notch_ev.notch = true;
        notch_ev.dy = -3.0;
        assert_eq!(acc.push(&notch_ev), Some(-3.0));
    }

    #[test]
    fn lowers_controls_with_keys_disabled_states_scrollable_col_and_fluid_progress() {
        let tokens = ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()));
        let tree = ValidatedTree::parse(ui::Tree {
            nodes: vec![
                ui::Node::ListRow(ui::ListRowProps {
                    label: "Disabled Row".to_owned(),
                    icon: Some(ui::Icon::Wifi),
                    icon_tone: None,
                    meta: Some("meta".to_owned()),
                    trailing: None,
                    selected: false,
                    disabled: true,
                    on_press: Some(1),
                }),
                ui::Node::ToggleSwitch(ui::SwitchProps {
                    checked: true,
                    label: "Bluetooth".to_owned(),
                    disabled: true,
                    on_toggle: Some(2),
                }),
                ui::Node::Segmented(ui::SegmentedProps {
                    options: vec!["Off".to_owned(), "On".to_owned()],
                    selected: 1,
                    disabled: true,
                    on_select: Some(3),
                }),
                ui::Node::ProgressTrack(ui::ProgressTrackProps {
                    value: 0.65,
                    width: None,
                    muted: false,
                    tone: None,
                }),
                ui::Node::EmptyState(ui::EmptyStateProps {
                    icon: ui::Icon::WifiSlash,
                    message: "Location access is required to scan nearby networks".to_owned(),
                    action: Some(ui::EmptyAction {
                        label: "Allow Location".to_owned(),
                        on_action: 4,
                    }),
                }),
                ui::Node::Label(ui::LabelProps {
                    text: "A long status hint that wraps cleanly instead of hard clipping"
                        .to_owned(),
                    size: Some(11.5),
                    weight: None,
                    tone: Some(ui::Tone::FgMuted),
                    tabular: false,
                    align: None,
                    width: None,
                    max_width: None,
                    truncate: false,
                }),
                ui::Node::Col(ui::ColProps {
                    gap: 6.0,
                    align: None,
                    justify: None,
                    max_height: Some(160.0),
                    children: vec![0, 1, 2, 3, 4, 5],
                }),
                ui::Node::Popover(ui::PopoverProps {
                    width: 304.0,
                    children: vec![6],
                }),
            ],
            root: 7,
        })
        .expect("valid controls tree");

        let els = layout_elements(
            render_tree_to_el(&tokens, &tree, RenderOptions::default()),
            (360.0, 400.0),
        );
        let row_el = els
            .iter()
            .find(|e| e.key.as_deref() == Some("list-row:Disabled Row:0"))
            .expect("list row key");
        assert!(row_el.disabled);

        let sw_el = els
            .iter()
            .find(|e| e.key.as_deref() == Some("switch:Bluetooth:0"))
            .expect("switch key");
        assert!(sw_el.disabled);

        let seg_el = els
            .iter()
            .find(|e| e.key.as_deref() == Some("segmented:Off|On:0:0"))
            .expect("segmented option key");
        assert!(seg_el.disabled);

        let action_el = els
            .iter()
            .find(|e| e.key.as_deref() == Some("empty-action:Allow Location:0"))
            .expect("empty action button key");
        assert!(action_el.rect[2] > 20.0);
    }
}
