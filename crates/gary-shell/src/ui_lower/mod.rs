//! Lowers validated `gary_plugin_sdk::UiTree` arenas onto `gary-ui` Tinted Glass Rune elements.

mod artwork;
mod controls;
mod icons;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use gary_plugin_sdk::ui::{
    ActionId, MAX_TREE_DEPTH, NodeId, PanelTrailing, StackProps, UiEvent, UiNode, UiTree,
};
use gary_plugin_sdk::{Align, Icon, Justify, Tone, Weight};
use gary_ui::{GlassKind, ListRowProps, ThemeTokens};
use rune::{
    Align as RuneAlign, Anim, Color, Cursor, Curve, Easing, El, Image, Pixels, ScrollSpec,
    SurfaceFit, TextStyle, TxHandler, col, el, row, text,
};

pub use artwork::ArtworkCache;
use controls::{
    render_empty_state, render_icon_button, render_menu_bar_item, render_progress_track,
    render_segmented, render_slider, render_toggle_switch,
};
pub use icons::{IconCache, render_icon_with_cache};

pub(crate) const DEFAULT_LABEL_SIZE: f32 = 12.5;
pub(crate) const DEFAULT_ICON_SIZE: f32 = icons::DEFAULT_ICON_SIZE;
pub(crate) const DEFAULT_BAR_PILL_GAP: f32 = 5.0;
pub(crate) const DEFAULT_BAR_PILL_PX: f32 = 7.0;
pub(crate) const DEFAULT_ICON_BUTTON_SIZE: f32 = 28.0;
pub(crate) const DEFAULT_ICON_BUTTON_ICON_SIZE: f32 = 13.5;

/// Callback invoked by Rune interactive controls when a plugin UI event fires.
pub type UiEventSink = Rc<dyn Fn(UiEvent)>;

/// Resolver mapping an SF Symbol name and logical point size to a native [`Image`].
pub type SymbolResolver = Arc<dyn Fn(&str, f32) -> Option<Image> + Send + Sync>;

/// Optional host-owned assets consulted while lowering a [`UiTree`].
#[derive(Clone, Copy, Default)]
pub struct RenderAssets<'a> {
    pub symbols: Option<&'a SymbolResolver>,
    pub now_playing_artwork: Option<&'a Pixels>,
    pub icons: Option<&'a Rc<RefCell<IconCache>>>,
}

/// Callbacks and host-owned assets passed to [`render_tree_to_el`].
#[derive(Clone, Default)]
pub struct RenderOptions<'a> {
    pub on_event: Option<UiEventSink>,
    pub assets: RenderAssets<'a>,
    pub panel_open: bool,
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

    /// Attaches host-owned assets (SF Symbol resolver, icon cache, and album artwork).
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

    /// Marks the rendered menu bar item as active when its panel surface is currently open.
    #[must_use]
    pub fn with_panel_open(mut self, panel_open: bool) -> Self {
        self.panel_open = panel_open;
        self
    }
}

pub(super) struct LowerCtx<'a> {
    pub(super) tokens: &'a ThemeTokens,
    tree: &'a UiTree,
    pub(super) on_event: Option<&'a UiEventSink>,
    pub(super) assets: RenderAssets<'a>,
    pub(super) panel_open: bool,
    local_icons: IconCache,
    control_counts: BTreeMap<(&'static str, String), usize>,
}

impl LowerCtx<'_> {
    pub(super) fn next_key(&mut self, kind: &'static str, identity: &str) -> String {
        let count = self
            .control_counts
            .entry((kind, identity.to_owned()))
            .or_insert(0);
        let occ = *count;
        *count = occ.saturating_add(1);
        format!("{kind}:{identity}:{occ}")
    }

    pub(super) fn render_icon(&mut self, icon: Icon, size: f32, color: Color) -> El {
        if let Some(shared) = self.assets.icons
            && let Ok(mut cache) = shared.try_borrow_mut()
        {
            return render_icon_with_cache(&mut cache, icon, size, color, self.assets.symbols);
        }
        render_icon_with_cache(
            &mut self.local_icons,
            icon,
            size,
            color,
            self.assets.symbols,
        )
    }
}

pub(super) fn hover_anim() -> Anim {
    Curve::tween_proportional(0.1, Easing::EASE_OUT)
}

pub(super) fn apply_interactive_chrome(elem: El, tokens: &ThemeTokens, active: bool) -> El {
    let anim = hover_anim();
    elem.hover(if active {
        tokens.selected_hover
    } else {
        tokens.hover
    })
    .press(tokens.press)
    .hover_motion(anim, anim)
    .cursor(Cursor::Pointer)
}

pub(super) fn resolve_tone(tokens: &ThemeTokens, tone: Tone) -> Color {
    match tone {
        Tone::Fg => tokens.fg,
        Tone::FgSecondary => tokens.fg_secondary,
        Tone::FgMuted => tokens.fg_muted,
        Tone::FgFaint => tokens.fg_faint,
        Tone::Accent => tokens.accent,
        Tone::Good => tokens.good,
        Tone::Warn => tokens.warn,
        Tone::Bad => tokens.bad,
    }
}

fn map_align(align: Option<Align>) -> RuneAlign {
    match align.unwrap_or(Align::Start) {
        Align::Start => RuneAlign::Start,
        Align::Center => RuneAlign::Center,
        Align::End => RuneAlign::End,
    }
}

fn apply_items(elem: El, align: Option<Align>) -> El {
    match align.unwrap_or(Align::Start) {
        Align::Start => elem.items_start(),
        Align::Center => elem.items_center(),
        Align::End => elem.items_end(),
    }
}

fn apply_justify(elem: El, justify: Option<Justify>) -> El {
    match justify.unwrap_or(Justify::Start) {
        Justify::Start => elem.justify_start(),
        Justify::Center => elem.justify_center(),
        Justify::End => elem.justify_end(),
        Justify::Between => elem.justify_between(),
    }
}

fn map_weight(weight: Option<Weight>) -> f32 {
    match weight.unwrap_or(Weight::Regular) {
        Weight::Regular => 400.0,
        Weight::Medium => 500.0,
        Weight::Semibold => 600.0,
    }
}

/// Lowers a validated [`UiTree`] into a Rune [`El`] styled with `tokens`.
#[must_use]
pub fn render_tree_to_el(tokens: &ThemeTokens, tree: &UiTree, opts: RenderOptions<'_>) -> El {
    let mut cx = LowerCtx {
        tokens,
        tree,
        on_event: opts.on_event.as_ref(),
        assets: opts.assets,
        panel_open: opts.panel_open,
        local_icons: IconCache::new(),
        control_counts: BTreeMap::new(),
    };
    render_node(&mut cx, tree.root, 0, false)
}

pub(super) fn render_children(
    cx: &mut LowerCtx<'_>,
    ids: &[NodeId],
    depth: usize,
    in_row: bool,
) -> Vec<El> {
    ids.iter()
        .map(|&child| render_node(cx, child, depth + 1, in_row))
        .collect()
}

pub(super) fn wire_press(elem: El, on_event: Option<&UiEventSink>, action: Option<ActionId>) -> El {
    if let Some(sink) = on_event
        && let Some(action) = action
    {
        let sink = Rc::clone(sink);
        elem.on_press(TxHandler::any(move |_| sink(UiEvent::Press(action))))
    } else {
        elem
    }
}

fn row_needs_full_width(tree: &UiTree, props: &StackProps, depth: usize) -> bool {
    if depth > MAX_TREE_DEPTH {
        return false;
    }
    if matches!(
        props.justify,
        Some(Justify::Center | Justify::End | Justify::Between)
    ) {
        return true;
    }
    props
        .children
        .iter()
        .any(|&cid| match tree.nodes.get(cid as usize) {
            Some(
                UiNode::Slider(_)
                | UiNode::Spacer
                | UiNode::Col(_)
                | UiNode::ListRow(_)
                | UiNode::Segmented(_)
                | UiNode::Hairline
                | UiNode::ProgressTrack(_),
            ) => true,
            Some(UiNode::Label(l)) => l.truncate,
            Some(UiNode::Row(nested)) => row_needs_full_width(tree, nested, depth + 1),
            _ => false,
        })
}

fn render_node(cx: &mut LowerCtx<'_>, id: NodeId, depth: usize, in_row: bool) -> El {
    if depth > MAX_TREE_DEPTH {
        return el();
    }
    let Some(node) = cx.tree.nodes.get(id as usize) else {
        return el();
    };

    let tokens = cx.tokens;
    match node {
        UiNode::MenuBarItem(p) => render_menu_bar_item(cx, p, depth),
        UiNode::Panel(p) => {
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
        UiNode::Osd(p) => {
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
        UiNode::PanelHeader(p) => {
            let trailing = match &p.trailing {
                Some(PanelTrailing::Subtitle(sub)) => Some(
                    text(sub)
                        .font(TextStyle::new(11.5, 400.0).features("'tnum' 1"))
                        .color(tokens.fg_muted)
                        .nowrap()
                        .truncate(),
                ),
                Some(PanelTrailing::Node(nid)) => Some(render_node(cx, *nid, depth + 1, false)),
                None => None,
            };
            gary_ui::panel_header(tokens, &p.title, trailing)
        }
        UiNode::SectionLabel(s) => gary_ui::section_label(tokens, s),
        UiNode::Hairline => gary_ui::hairline(tokens),
        UiNode::ListRow(p) => {
            let row_key = cx.next_key("list-row", &p.label);
            let icon = p.icon.map(|ic| {
                let color = if p.selected {
                    tokens.fg
                } else {
                    resolve_tone(tokens, p.icon_tone.unwrap_or(Tone::FgSecondary))
                };
                cx.render_icon(ic, DEFAULT_ICON_SIZE, color)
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
        UiNode::Slider(p) => render_slider(cx, p, in_row),
        UiNode::ToggleSwitch(p) => render_toggle_switch(cx, p),
        UiNode::IconButton(p) => render_icon_button(cx, p),
        UiNode::ProgressTrack(p) => render_progress_track(cx, p, in_row),
        UiNode::EmptyState(p) => render_empty_state(cx, p),
        UiNode::NowPlayingArtwork(p) => {
            let r = p.radius.unwrap_or(0.0);
            if let Some(pixels) = cx.assets.now_playing_artwork {
                el().size(p.size, p.size)
                    .shrink_by(0.0)
                    .radius(r)
                    .clip_rounded(r)
                    .border(1.0, tokens.border_subtle)
                    .pixels_fit(pixels, SurfaceFit::Fill)
            } else {
                let well = tokens.fg.alpha(if tokens.is_dark { 0.06 } else { 0.05 });
                let note = cx.render_icon(Icon::MusicNote, 20.0, tokens.fg_muted);
                el().size(p.size, p.size)
                    .shrink_by(0.0)
                    .radius(r)
                    .center()
                    .fill(well)
                    .border(1.0, tokens.border_subtle)
                    .child(note)
            }
        }
        UiNode::Segmented(p) => render_segmented(cx, p),
        UiNode::Symbol(p) => {
            let color = resolve_tone(tokens, p.tone.unwrap_or(Tone::Fg));
            cx.render_icon(p.icon, p.size.unwrap_or(DEFAULT_ICON_SIZE), color)
        }
        UiNode::Label(p) => {
            let mut style =
                TextStyle::new(p.size.unwrap_or(DEFAULT_LABEL_SIZE), map_weight(p.weight));
            if p.tabular {
                style = style.features("'tnum' 1");
            }
            let mut lbl = text(&p.text)
                .font(style)
                .color(resolve_tone(tokens, p.tone.unwrap_or(Tone::Fg)))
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
        UiNode::Row(p) => {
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
        UiNode::Col(p) => {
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
        UiNode::Spacer => el().grow(1.0),
    }
}

#[cfg(test)]
mod tests {
    use gary_config::{Palette, Theme};
    use gary_plugin_sdk::Percent;
    use gary_plugin_sdk::ui::{
        ArtworkProps, ColProps, EmptyAction, EmptyStateProps, Label, ListRowProps,
        PanelHeaderProps, PanelProps, ProgressTrack, SegmentedProps, SliderProps, SwitchProps,
    };
    use rune::{Cx, Env, GesturePhase, Runtime, WheelEvent};

    use super::controls::ScrollAccumulator;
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
    fn lowers_valid_panel_and_stable_slider_keys_without_action_id() {
        let tokens = ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()));
        let make_tree = |action_id: u32, value: f32| {
            let tree = UiTree {
                nodes: vec![
                    UiNode::PanelHeader(PanelHeaderProps {
                        title: "Sound".to_owned(),
                        trailing: Some(PanelTrailing::Subtitle("50%".to_owned())),
                    }),
                    UiNode::Slider(SliderProps {
                        value: Percent::clamped(value),
                        label: "Volume".to_owned(),
                        disabled: false,
                        tone: None,
                        on_change: Some(action_id),
                    }),
                    UiNode::Panel(PanelProps {
                        width: 304.0,
                        children: vec![0, 1],
                    }),
                ],
                root: 2,
            };
            tree.validate().expect("valid tree");
            tree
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
        let long_title = "A Very Long Track Title That Must Truncate Within The Panel Bounds Without Overflowing";
        let tree = UiTree {
            nodes: vec![
                UiNode::NowPlayingArtwork(ArtworkProps {
                    size: 54.0,
                    radius: Some(9.0),
                }),
                UiNode::Label(
                    Label::new(long_title)
                        .size(13.0)
                        .weight(Weight::Semibold)
                        .tone(Tone::Fg)
                        .truncate(),
                ),
                UiNode::Label(
                    Label::new("Artist Name")
                        .size(11.5)
                        .weight(Weight::Regular)
                        .tone(Tone::FgSecondary)
                        .truncate(),
                ),
                UiNode::Col(ColProps {
                    gap: 3.0,
                    align: None,
                    justify: None,
                    max_height: None,
                    children: vec![1, 2],
                }),
                UiNode::Row(StackProps {
                    gap: 12.0,
                    align: Some(Align::Center),
                    justify: None,
                    children: vec![0, 3],
                }),
                UiNode::Panel(PanelProps {
                    width: 304.0,
                    children: vec![4],
                }),
            ],
            root: 5,
        };
        tree.validate().expect("valid now-playing row tree");

        let els = layout_elements(
            render_tree_to_el(&tokens, &tree, RenderOptions::default()),
            (400.0, 200.0),
        );
        let title_el = els
            .iter()
            .find(|e| e.text.as_deref() == Some(long_title))
            .expect("title label laid out");
        const MAX_TITLE_WIDTH: f32 = 304.0 - 2.0 * 14.0 - 54.0 - 12.0;
        assert!(
            title_el.rect[2] > 50.0 && title_el.rect[2] <= MAX_TITLE_WIDTH + 2.0,
            "truncating title inside Row -> Col must stay within {MAX_TITLE_WIDTH}pt, got rect={:?}",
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

        ev.dy = 5.0;
        assert_eq!(acc.push(&ev), None);
        ev.phase = GesturePhase::Ended;
        assert_eq!(acc.push(&ev), None);

        ev.phase = GesturePhase::Moved;
        ev.dy = 6.0;
        assert_eq!(acc.push(&ev), None);
        ev.cancelled = true;
        assert_eq!(acc.push(&ev), None);

        let mut notch_ev = WheelEvent::default();
        notch_ev.precise = false;
        notch_ev.notch = true;
        notch_ev.dy = -3.0;
        assert_eq!(acc.push(&notch_ev), Some(-3.0));
    }

    #[test]
    fn lowers_controls_with_keys_disabled_states_scrollable_col_and_fluid_progress() {
        let tokens = ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()));
        let tree = UiTree {
            nodes: vec![
                UiNode::ListRow(ListRowProps {
                    label: "Disabled Row".to_owned(),
                    icon: Some(Icon::Wifi),
                    icon_tone: None,
                    meta: Some("meta".to_owned()),
                    trailing: None,
                    selected: false,
                    disabled: true,
                    on_press: Some(1),
                }),
                UiNode::ToggleSwitch(SwitchProps {
                    checked: true,
                    label: "Bluetooth".to_owned(),
                    disabled: true,
                    on_toggle: Some(2),
                }),
                UiNode::Segmented(SegmentedProps {
                    options: vec!["Off".to_owned(), "On".to_owned()],
                    selected: 1,
                    disabled: true,
                    on_select: Some(3),
                }),
                UiNode::ProgressTrack(ProgressTrack::new(Percent::clamped(0.65))),
                UiNode::EmptyState(EmptyStateProps {
                    icon: Icon::WifiSlash,
                    message: "Location access is required to scan nearby networks".to_owned(),
                    action: Some(EmptyAction {
                        label: "Allow Location".to_owned(),
                        on_action: 4,
                    }),
                }),
                UiNode::Label(
                    Label::new("A long status hint that wraps cleanly instead of hard clipping")
                        .size(11.5)
                        .tone(Tone::FgMuted),
                ),
                UiNode::Col(ColProps {
                    gap: 6.0,
                    align: None,
                    justify: None,
                    max_height: Some(160.0),
                    children: vec![0, 1, 2, 3, 4, 5],
                }),
                UiNode::Panel(PanelProps {
                    width: 304.0,
                    children: vec![6],
                }),
            ],
            root: 7,
        };
        tree.validate().expect("valid controls tree");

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
