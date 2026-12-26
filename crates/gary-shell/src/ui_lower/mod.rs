//! Lowers `gary_plugin_sdk::UiTree` nodes onto `gary-ui` Carbon Glass Rune elements.

mod artwork;
mod controls;
mod icons;
mod sparkline;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;

use gary_plugin_sdk::ui::{
    ActionId, MAX_TREE_DEPTH, PanelTrailing, StackProps, UiEvent, UiNode, UiTree,
};
use gary_plugin_sdk::{Align, Icon, Justify, Tone, Weight};
use gary_ui::{GlassSurfaceProps, ListRowProps, ThemeTokens};
use rune::{
    Align as RuneAlign, Anim, Color, Cursor, Easing, El, Image, LoopSpec, Pixels, ScrollSpec,
    SurfaceFit, TextStyle, TxHandler, col, el, row, text,
};

pub use artwork::ArtworkCache;
pub(crate) use controls::ScrollAccumulator;
use controls::{
    render_empty_state, render_icon_button, render_menu_bar_item, render_progress_track,
    render_segmented, render_slider, render_toggle_switch,
};
pub use icons::{IconCache, render_icon_with_cache};
pub use sparkline::render_sparkline_with_cache;

pub(crate) const DEFAULT_LABEL_SIZE: f32 = 12.5;
pub(crate) const DEFAULT_ICON_SIZE: f32 = icons::DEFAULT_ICON_SIZE;
pub(crate) const DEFAULT_BAR_PILL_GAP: f32 = 4.0;
pub(crate) const DEFAULT_BAR_PILL_PX: f32 = 6.0;
pub(crate) const DEFAULT_ICON_BUTTON_SIZE: f32 = 28.0;
pub(crate) const DEFAULT_ICON_BUTTON_ICON_SIZE: f32 = 13.5;
const PANEL_RADIUS: f32 = 10.0;
const PANEL_OUTER_PX: f32 = 5.0;
const PANEL_CONTENT_INSET: f32 = 7.0;
const PANEL_PY: f32 = 10.0;
const PANEL_GAP: f32 = 10.0;
pub const MARQUEE_CHAR_WIDTH_FACTOR: f32 = 0.54;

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

pub(crate) type ScrollAccumMap = Rc<RefCell<BTreeMap<ActionId, Rc<RefCell<ScrollAccumulator>>>>>;

/// Callbacks and host-owned assets passed to [`render_tree_to_el`].
#[derive(Clone, Default)]
pub struct RenderOptions<'a> {
    pub on_event: Option<UiEventSink>,
    pub assets: RenderAssets<'a>,
    pub hovered_marquees: Option<&'a Rc<RefCell<BTreeSet<String>>>>,
    pub(crate) scroll_accums: Option<&'a ScrollAccumMap>,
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

    /// Attaches the hovered-marquee key set owned outside `SlotCell` borrow scope.
    #[must_use]
    pub fn with_hovered_marquees(
        mut self,
        hovered_marquees: Option<&'a Rc<RefCell<BTreeSet<String>>>>,
    ) -> Self {
        self.hovered_marquees = hovered_marquees;
        self
    }

    /// Attaches persistent scroll accumulators surviving bar redraws.
    #[must_use]
    pub(crate) fn with_scroll_accums(mut self, scroll_accums: Option<&'a ScrollAccumMap>) -> Self {
        self.scroll_accums = scroll_accums;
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
    pub(super) on_event: Option<&'a UiEventSink>,
    pub(super) assets: RenderAssets<'a>,
    pub(super) hovered_marquees: Option<&'a Rc<RefCell<BTreeSet<String>>>>,
    pub(super) scroll_accums: Option<&'a ScrollAccumMap>,
    pub(super) panel_open: bool,
    local_icons: IconCache,
    control_counts: BTreeMap<u64, usize>,
    pub(super) key_buf: String,
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 14_695_981_039_346_656_037;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(1_099_511_628_211);
    }
    hash
}

impl LowerCtx<'_> {
    fn bump_key_buf_count(&mut self) -> usize {
        let hash = fnv1a_64(self.key_buf.as_bytes());
        if let Some(count) = self.control_counts.get_mut(&hash) {
            let occ = *count;
            *count = occ.saturating_add(1);
            return occ;
        }
        self.control_counts.insert(hash, 1);
        0
    }

    pub(super) fn next_key_into(&mut self, kind: &'static str, identity: &str) {
        self.key_buf.clear();
        let _ok = write!(&mut self.key_buf, "{kind}:{identity}").is_ok();
        let occ = self.bump_key_buf_count();
        let _ok = write!(&mut self.key_buf, ":{occ}").is_ok();
    }

    pub(super) fn next_key_joined_into(&mut self, kind: &'static str, parts: &[String], sep: char) {
        self.key_buf.clear();
        let _ok = write!(&mut self.key_buf, "{kind}:").is_ok();
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                self.key_buf.push(sep);
            }
            self.key_buf.push_str(part);
        }
        let occ = self.bump_key_buf_count();
        let _ok = write!(&mut self.key_buf, ":{occ}").is_ok();
    }

    pub(super) fn next_key(&mut self, kind: &'static str, identity: &str) -> String {
        self.next_key_into(kind, identity);
        self.key_buf.clone()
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

    pub(super) fn render_sparkline(
        &mut self,
        values: &[f32],
        width: f32,
        height: f32,
        color: Color,
    ) -> El {
        if let Some(shared) = self.assets.icons
            && let Ok(mut cache) = shared.try_borrow_mut()
        {
            return render_sparkline_with_cache(&mut cache, values, width, height, color);
        }
        render_sparkline_with_cache(&mut self.local_icons, values, width, height, color)
    }
}

pub(super) fn apply_interactive_chrome(elem: El, tokens: &ThemeTokens, active: bool) -> El {
    elem.hover(if active {
        tokens.selected_hover
    } else {
        tokens.hover
    })
    .press(tokens.press)
    .hover_motion(Anim::INSTANT, gary_ui::hover_exit_anim())
    .press_scale(0.97)
    .press_motion(gary_ui::press_down_anim(), gary_ui::press_up_anim())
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

/// Lowers a [`UiTree`] into a Rune [`El`] styled with `tokens`.
#[must_use]
pub fn render_tree_to_el(tokens: &ThemeTokens, tree: &UiTree, opts: RenderOptions<'_>) -> El {
    let mut cx = LowerCtx {
        tokens,
        on_event: opts.on_event.as_ref(),
        assets: opts.assets,
        hovered_marquees: opts.hovered_marquees,
        scroll_accums: opts.scroll_accums,
        panel_open: opts.panel_open,
        local_icons: IconCache::new(),
        control_counts: BTreeMap::new(),
        key_buf: String::new(),
    };
    render_node(&mut cx, tree, 0, false)
}

pub(super) fn render_children(
    cx: &mut LowerCtx<'_>,
    nodes: &[UiNode],
    depth: usize,
    in_row: bool,
) -> Vec<El> {
    nodes
        .iter()
        .map(|child| render_node(cx, child, depth + 1, in_row))
        .collect()
}

fn render_panel_children(cx: &mut LowerCtx<'_>, nodes: &[UiNode], depth: usize) -> Vec<El> {
    if depth > MAX_TREE_DEPTH {
        return Vec::new();
    }
    nodes
        .iter()
        .map(|child| match child {
            UiNode::ListRow(_) | UiNode::Hairline => render_node(cx, child, depth + 1, false),
            UiNode::Col(p) => {
                let nested = render_panel_children(cx, &p.children, depth + 1);
                let mut c = col().w_full().gap(p.gap);
                if let Some(max_h) = p.max_height {
                    c = c.max_h(max_h).scroll(ScrollSpec::default());
                }
                apply_justify(apply_items(c, p.align), p.justify).children(nested)
            }
            _ => el().w_full().px(PANEL_CONTENT_INSET).child(render_node(
                cx,
                child,
                depth + 1,
                false,
            )),
        })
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

fn row_needs_full_width(props: &StackProps, depth: usize) -> bool {
    if depth > MAX_TREE_DEPTH {
        return false;
    }
    if matches!(
        props.justify,
        Some(Justify::Center | Justify::End | Justify::Between)
    ) {
        return true;
    }
    props.children.iter().any(|child| match child {
        UiNode::Slider(_)
        | UiNode::Spacer
        | UiNode::Col(_)
        | UiNode::ListRow(_)
        | UiNode::Segmented(_)
        | UiNode::Hairline
        | UiNode::ProgressTrack(_) => true,
        UiNode::Label(l) => l.truncate,
        UiNode::Row(nested) => row_needs_full_width(nested, depth + 1),
        _ => false,
    })
}

fn render_node(cx: &mut LowerCtx<'_>, node: &UiNode, depth: usize, in_row: bool) -> El {
    if depth > MAX_TREE_DEPTH {
        return el();
    }

    let tokens = cx.tokens;
    match node {
        UiNode::MenuBarItem(p) => render_menu_bar_item(cx, p, depth),
        UiNode::Panel(p) => {
            let children = render_panel_children(cx, &p.children, depth);
            el().px(14.0).py(14.0).child(gary_ui::glass_surface(
                tokens,
                GlassSurfaceProps {
                    width: p.width,
                    radius: PANEL_RADIUS,
                    px: PANEL_OUTER_PX,
                    py: PANEL_PY,
                    gap: PANEL_GAP,
                },
                children,
            ))
        }
        UiNode::Osd(p) => {
            let children = render_children(cx, &p.children, depth, true);
            let content = row().w_full().items_center().gap(12.0).children(children);
            el().px(12.0).py(12.0).child(gary_ui::glass_surface(
                tokens,
                GlassSurfaceProps {
                    width: p.width,
                    radius: 18.0,
                    px: 16.0,
                    py: 10.0,
                    gap: 0.0,
                },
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
                Some(PanelTrailing::Node(child)) => Some(render_node(cx, child, depth + 1, false)),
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
                let icon_size = if ic == Icon::Dot {
                    7.0
                } else {
                    DEFAULT_ICON_SIZE
                };
                cx.render_icon(ic, icon_size, color)
            });
            let trailing = p
                .trailing
                .as_deref()
                .map(|child| render_node(cx, child, depth + 1, false));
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
                    .role("image")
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
        UiNode::Sparkline(p) => {
            cx.render_sparkline(&p.values, p.width, p.height, tokens.fg.alpha(0.85))
        }
        UiNode::Symbol(p) => {
            let color = resolve_tone(tokens, p.tone.unwrap_or(Tone::Fg));
            cx.render_icon(p.icon, p.size.unwrap_or(DEFAULT_ICON_SIZE), color)
        }
        UiNode::Label(p) => {
            let size = p.size.unwrap_or(DEFAULT_LABEL_SIZE);
            let mut style = TextStyle::new(size, map_weight(p.weight));
            if p.tabular {
                style = style.features("'tnum' 1");
            }
            let color = resolve_tone(tokens, p.tone.unwrap_or(Tone::Fg));
            if p.marquee {
                let w = p.width.or(p.max_width).unwrap_or(200.0);
                let est_text_px =
                    (p.text.chars().count() as f32) * size * MARQUEE_CHAR_WIDTH_FACTOR;
                if est_text_px > w && !p.text.is_empty() {
                    let viewport_key = cx.next_key("marquee", &p.text);
                    let base_len = cx.key_buf.len();
                    let active = cx.hovered_marquees.is_some_and(|set| {
                        set.try_borrow().is_ok_and(|g| g.contains(&viewport_key))
                    });
                    let mut vp = row()
                        .key(viewport_key.clone())
                        .w(w)
                        .max_w(w)
                        .min_w(0.0)
                        .clip_x();
                    if let Some(set) = cx.hovered_marquees {
                        let set = Rc::clone(set);
                        let key = viewport_key.clone();
                        vp = vp.on_hover_change_any(move |inside, tx| {
                            if let Ok(mut g) = set.try_borrow_mut() {
                                let changed = if inside {
                                    g.insert(key.clone())
                                } else {
                                    g.remove(&key)
                                };
                                if changed {
                                    tx.instant();
                                }
                            }
                        });
                    }
                    if active {
                        let gap = 36.0;
                        let speed = 44.0;
                        let period =
                            ((f64::from(est_text_px) + f64::from(gap)) / speed).clamp(1.5, 30.0);
                        let mut copy = |suffix: &str| {
                            cx.key_buf.truncate(base_len);
                            cx.key_buf.push_str(suffix);
                            row().key(cx.key_buf.as_str()).pr(gap).shrink_by(0.0).child(
                                text(&p.text)
                                    .font(style)
                                    .color(color)
                                    .nowrap()
                                    .shrink_by(0.0),
                            )
                        };
                        let c0 = copy(":c0");
                        let c1 = copy(":c1");
                        let c2 = copy(":c2");
                        cx.key_buf.truncate(base_len);
                        cx.key_buf.push_str(":track");
                        let track = row()
                            .key(cx.key_buf.as_str())
                            .shrink_by(0.0)
                            .child(c0)
                            .child(c1)
                            .child(c2)
                            .looping(
                                LoopSpec::slide(period, [0.0, 0.0], [-1.0 / 3.0, 0.0])
                                    .easing(Easing::LINEAR),
                            );
                        vp = vp.child(track);
                    } else {
                        vp = vp.child(
                            text(&p.text)
                                .font(style)
                                .color(color)
                                .max_w(w)
                                .nowrap()
                                .truncate_fade(),
                        );
                    }
                    return vp;
                }
                return text(&p.text)
                    .font(style)
                    .color(color)
                    .align(map_align(p.align))
                    .max_w(w)
                    .nowrap()
                    .truncate();
            }
            if p.pill {
                let mut inner = text(&p.text)
                    .font(style)
                    .color(tokens.on_accent)
                    .align(map_align(p.align));
                inner = if p.truncate {
                    inner.nowrap().truncate()
                } else {
                    inner.nowrap()
                };
                let mut pill_el = el()
                    .h(22.0)
                    .radius(6.0)
                    .fill(tokens.accent)
                    .center()
                    .child(inner);
                if let Some(w) = p.width {
                    pill_el = pill_el.w(w);
                } else {
                    if let Some(mw) = p.max_width {
                        pill_el = pill_el.max_w(mw);
                    }
                    pill_el = pill_el.px(6.0);
                }
                return pill_el;
            }
            let mut lbl = text(&p.text)
                .font(style)
                .color(color)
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
            let needs_full_w = row_needs_full_width(p, depth);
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
