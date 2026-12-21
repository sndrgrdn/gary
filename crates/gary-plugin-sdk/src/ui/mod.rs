//! Declarative flat-arena UI tree, validation, and ergonomic builders.

mod nodes;

use std::rc::Rc;

pub(crate) use nodes::ActionBinding;
pub use nodes::{
    ActionId, ActionMap, ArtworkProps, BarPillProps, ColProps, DragPhase, EmptyAction,
    EmptyStateProps, IconButtonProps, Label, ListRowProps, MAX_SEGMENTED_OPTIONS, MAX_TREE_DEPTH,
    MAX_TREE_NODES, NodeId, OsdPillProps, PanelHeaderProps, PanelTrailing, PopoverProps,
    ProgressTrack, SegmentedProps, SliderProps, StackProps, SwitchProps, Symbol, UiEvent, UiNode,
    UiTree,
};

use crate::scalars::{Align, Icon, Justify, Percent, Surface, Tone};

const MAX_ACTIONS_PER_SURFACE: u32 = 999_999;

/// Builder properties for a menu-bar pill container.
pub struct BarPill<E> {
    pub label: String,
    pub active: bool,
    pub gap: Option<f32>,
    pub px: Option<f32>,
    pub on_press: Option<E>,
    pub on_middle_press: Option<E>,
    pub on_scroll: Option<Rc<dyn Fn(f32) -> E>>,
}

impl<E> BarPill<E> {
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            active: false,
            gap: None,
            px: None,
            on_press: None,
            on_middle_press: None,
            on_scroll: None,
        }
    }

    #[must_use]
    pub const fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    #[must_use]
    pub const fn gap(mut self, gap: f32) -> Self {
        self.gap = Some(gap);
        self
    }

    #[must_use]
    pub const fn px(mut self, px: f32) -> Self {
        self.px = Some(px);
        self
    }

    #[must_use]
    pub fn on_press(mut self, event: E) -> Self {
        self.on_press = Some(event);
        self
    }

    #[must_use]
    pub fn on_middle_press(mut self, event: E) -> Self {
        self.on_middle_press = Some(event);
        self
    }

    #[must_use]
    pub fn on_scroll(mut self, map: impl Fn(f32) -> E + 'static) -> Self {
        self.on_scroll = Some(Rc::new(map));
        self
    }
}

/// Builder properties for a flex stack (`row` or `col`).
#[derive(Clone, Copy, Debug)]
pub struct Stack {
    pub gap: f32,
    pub align: Option<Align>,
    pub justify: Option<Justify>,
}

impl Stack {
    #[must_use]
    pub const fn gap(gap: f32) -> Self {
        Self {
            gap,
            align: None,
            justify: None,
        }
    }

    #[must_use]
    pub const fn align(mut self, align: Align) -> Self {
        self.align = Some(align);
        self
    }

    #[must_use]
    pub const fn justify(mut self, justify: Justify) -> Self {
        self.justify = Some(justify);
        self
    }
}

/// Builder properties for an interactive popover list row.
pub struct ListRow<E> {
    pub label: String,
    pub icon: Option<Icon>,
    pub icon_tone: Option<Tone>,
    pub meta: Option<String>,
    pub selected: bool,
    pub disabled: bool,
    pub on_press: Option<E>,
}

impl<E> ListRow<E> {
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            icon_tone: None,
            meta: None,
            selected: false,
            disabled: false,
            on_press: None,
        }
    }

    #[must_use]
    pub const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    #[must_use]
    pub const fn icon_tone(mut self, tone: Tone) -> Self {
        self.icon_tone = Some(tone);
        self
    }

    #[must_use]
    pub fn meta(mut self, meta: impl Into<String>) -> Self {
        self.meta = Some(meta.into());
        self
    }

    #[must_use]
    pub const fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub fn on_press(mut self, event: E) -> Self {
        self.on_press = Some(event);
        self
    }
}

enum SliderBinding<E> {
    Change(Rc<dyn Fn(Percent) -> E>),
    Drag(Rc<dyn Fn(Percent, DragPhase) -> E>),
}

/// Builder properties for a continuous slider control.
pub struct Slider<E> {
    pub value: Percent,
    pub label: String,
    pub disabled: bool,
    pub tone: Option<Tone>,
    on_change: Option<SliderBinding<E>>,
}

impl<E> Slider<E> {
    #[must_use]
    pub fn new(value: Percent, label: impl Into<String>) -> Self {
        Self {
            value,
            label: label.into(),
            disabled: false,
            tone: None,
            on_change: None,
        }
    }

    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub const fn tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }

    #[must_use]
    pub fn on_change(mut self, map: impl Fn(Percent) -> E + 'static) -> Self {
        self.on_change = Some(SliderBinding::Change(Rc::new(map)));
        self
    }

    #[must_use]
    pub fn on_drag(mut self, map: impl Fn(Percent, DragPhase) -> E + 'static) -> Self {
        self.on_change = Some(SliderBinding::Drag(Rc::new(map)));
        self
    }
}

/// Builder properties for a boolean toggle switch.
pub struct Switch<E> {
    pub checked: bool,
    pub label: String,
    pub disabled: bool,
    pub on_toggle: Option<Rc<dyn Fn(bool) -> E>>,
}

impl<E> Switch<E> {
    #[must_use]
    pub fn new(checked: bool, label: impl Into<String>) -> Self {
        Self {
            checked,
            label: label.into(),
            disabled: false,
            on_toggle: None,
        }
    }

    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub fn on_toggle(mut self, map: impl Fn(bool) -> E + 'static) -> Self {
        self.on_toggle = Some(Rc::new(map));
        self
    }
}

/// Builder properties for an icon button.
pub struct IconButton<E> {
    pub icon: Icon,
    pub label: String,
    pub active: bool,
    pub tone: Option<Tone>,
    pub size: Option<f32>,
    pub icon_size: Option<f32>,
    pub round: bool,
    pub on_press: Option<E>,
}

impl<E> IconButton<E> {
    #[must_use]
    pub fn new(icon: Icon, label: impl Into<String>) -> Self {
        Self {
            icon,
            label: label.into(),
            active: false,
            tone: None,
            size: None,
            icon_size: None,
            round: false,
            on_press: None,
        }
    }

    #[must_use]
    pub const fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    #[must_use]
    pub const fn tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }

    #[must_use]
    pub const fn size(mut self, size: f32) -> Self {
        self.size = Some(size);
        self
    }

    #[must_use]
    pub const fn icon_size(mut self, size: f32) -> Self {
        self.icon_size = Some(size);
        self
    }

    #[must_use]
    pub const fn round(mut self, round: bool) -> Self {
        self.round = round;
        self
    }

    #[must_use]
    pub fn on_press(mut self, event: E) -> Self {
        self.on_press = Some(event);
        self
    }
}

/// Builder properties for a mutually exclusive segmented control.
pub struct Segmented<E> {
    pub options: Vec<String>,
    pub selected: u32,
    pub disabled: bool,
    pub on_select: Option<Rc<dyn Fn(u32) -> E>>,
}

impl<E> Segmented<E> {
    #[must_use]
    pub fn new<I, S>(options: I, selected: u32) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            options: options.into_iter().map(Into::into).collect(),
            selected,
            disabled: false,
            on_select: None,
        }
    }

    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub fn on_select(mut self, map: impl Fn(u32) -> E + 'static) -> Self {
        self.on_select = Some(Rc::new(map));
        self
    }
}

/// Arena builder accumulating [`UiNode`]s and action bindings during `GaryPlugin::render`.
pub struct Ui<E> {
    nodes: Vec<UiNode>,
    root: Option<NodeId>,
    scopes: Vec<Vec<NodeId>>,
    actions: ActionMap<E>,
    action_base: u32,
    next_local_action: u32,
    action_overflowed: bool,
}

impl<E: Clone> Default for Ui<E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<E: Clone> Ui<E> {
    /// Creates a standalone UI builder whose action IDs start at `1`.
    #[must_use]
    pub fn new() -> Self {
        Self::with_base(0)
    }

    /// Creates a UI builder whose action IDs stay disjoint across surfaces and stable per render.
    #[must_use]
    pub fn for_surface(surface: Surface) -> Self {
        Self::with_base(surface.action_base())
    }

    fn with_base(action_base: u32) -> Self {
        Self {
            nodes: Vec::new(),
            root: None,
            scopes: Vec::new(),
            actions: ActionMap::default(),
            action_base,
            next_local_action: 1,
            action_overflowed: false,
        }
    }

    pub(crate) fn finish(self) -> Result<(Option<UiTree>, ActionMap<E>), String> {
        if self.action_overflowed {
            return Err("surface action id space exhausted".to_owned());
        }
        let tree = self.root.map(|root| UiTree {
            nodes: self.nodes,
            root,
        });
        Ok((tree, self.actions))
    }

    fn alloc_action(&mut self, binding: ActionBinding<E>) -> ActionId {
        if self.next_local_action > MAX_ACTIONS_PER_SURFACE {
            self.action_overflowed = true;
            return 0;
        }
        let local = self.next_local_action;
        self.next_local_action = self.next_local_action.saturating_add(1);
        let id = self.action_base.saturating_add(local);
        self.actions.insert(id, binding);
        id
    }

    fn push_node(&mut self, node: UiNode) -> NodeId {
        let id = u32::try_from(self.nodes.len()).unwrap_or(u32::MAX);
        self.nodes.push(node);
        if let Some(scope) = self.scopes.last_mut() {
            scope.push(id);
        } else {
            self.root = Some(id);
        }
        id
    }

    fn capture_children(&mut self, f: impl FnOnce(&mut Self)) -> Vec<NodeId> {
        self.scopes.push(Vec::new());
        f(self);
        self.scopes.pop().unwrap_or_default()
    }

    fn capture_optional(&mut self, f: impl FnOnce(&mut Self)) -> Option<NodeId> {
        self.capture_children(f).last().copied()
    }

    /// Emits a menu-bar pill container wrapping child nodes emitted by `f`.
    pub fn bar_pill(&mut self, props: BarPill<E>, f: impl FnOnce(&mut Self)) {
        let on_press = props
            .on_press
            .map(|e| self.alloc_action(ActionBinding::Press(e)));
        let on_middle_press = props
            .on_middle_press
            .map(|e| self.alloc_action(ActionBinding::MiddlePress(e)));
        let on_scroll = props
            .on_scroll
            .map(|m| self.alloc_action(ActionBinding::Scroll(m)));
        let children = self.capture_children(f);
        self.push_node(UiNode::BarPill(BarPillProps {
            label: props.label,
            active: props.active,
            gap: props.gap,
            px: props.px,
            on_press,
            on_middle_press,
            on_scroll,
            children,
        }));
    }

    /// Emits a popover container of width `width` wrapping child nodes emitted by `f`.
    pub fn popover(&mut self, width: f32, f: impl FnOnce(&mut Self)) {
        let children = self.capture_children(f);
        self.push_node(UiNode::Popover(PopoverProps { width, children }));
    }

    /// Emits an on-screen display pill container of width `width`.
    pub fn osd_pill(&mut self, width: f32, f: impl FnOnce(&mut Self)) {
        let children = self.capture_children(f);
        self.push_node(UiNode::OsdPill(OsdPillProps { width, children }));
    }

    /// Emits a panel header with only a title.
    pub fn panel_header(&mut self, title: impl Into<String>) {
        self.push_node(UiNode::PanelHeader(PanelHeaderProps {
            title: title.into(),
            trailing: None,
        }));
    }

    /// Emits a panel header with a trailing subtitle string.
    pub fn panel_header_subtitle(&mut self, title: impl Into<String>, subtitle: impl Into<String>) {
        self.push_node(UiNode::PanelHeader(PanelHeaderProps {
            title: title.into(),
            trailing: Some(PanelTrailing::Subtitle(subtitle.into())),
        }));
    }

    /// Emits a panel header with a trailing child node emitted by `trailing`.
    pub fn panel_header_with(
        &mut self,
        title: impl Into<String>,
        trailing: impl FnOnce(&mut Self),
    ) {
        let trailing_id = self.capture_optional(trailing);
        self.push_node(UiNode::PanelHeader(PanelHeaderProps {
            title: title.into(),
            trailing: trailing_id.map(PanelTrailing::Node),
        }));
    }

    /// Emits an uppercase section heading label.
    pub fn section_label(&mut self, text: impl Into<String>) {
        self.push_node(UiNode::SectionLabel(text.into()));
    }

    /// Emits a subtle horizontal divider line.
    pub fn hairline(&mut self) {
        self.push_node(UiNode::Hairline);
    }

    fn push_list_row(&mut self, props: ListRow<E>, trailing: Option<NodeId>) {
        let on_press = props
            .on_press
            .map(|e| self.alloc_action(ActionBinding::Press(e)));
        self.push_node(UiNode::ListRow(ListRowProps {
            label: props.label,
            icon: props.icon,
            icon_tone: props.icon_tone,
            meta: props.meta,
            trailing,
            selected: props.selected,
            disabled: props.disabled,
            on_press,
        }));
    }

    /// Emits a list row without a trailing child node.
    pub fn list_row(&mut self, props: ListRow<E>) {
        self.push_list_row(props, None);
    }

    /// Emits a list row with a trailing child node emitted by `trailing`.
    pub fn list_row_with(&mut self, props: ListRow<E>, trailing: impl FnOnce(&mut Self)) {
        let trailing_id = self.capture_optional(trailing);
        self.push_list_row(props, trailing_id);
    }

    /// Emits a continuous slider control.
    pub fn slider(&mut self, props: Slider<E>) {
        let on_change = props.on_change.map(|binding| {
            let action = match binding {
                SliderBinding::Change(m) => ActionBinding::Change(m),
                SliderBinding::Drag(m) => ActionBinding::Drag(m),
            };
            self.alloc_action(action)
        });
        self.push_node(UiNode::Slider(SliderProps {
            value: props.value,
            label: props.label,
            disabled: props.disabled,
            tone: props.tone,
            on_change,
        }));
    }

    /// Emits a boolean toggle switch.
    pub fn toggle_switch(&mut self, props: Switch<E>) {
        let on_toggle = props
            .on_toggle
            .map(|m| self.alloc_action(ActionBinding::Toggle(m)));
        self.push_node(UiNode::ToggleSwitch(SwitchProps {
            checked: props.checked,
            label: props.label,
            disabled: props.disabled,
            on_toggle,
        }));
    }

    /// Emits an icon button.
    pub fn icon_button(&mut self, props: IconButton<E>) {
        let on_press = props
            .on_press
            .map(|e| self.alloc_action(ActionBinding::Press(e)));
        self.push_node(UiNode::IconButton(IconButtonProps {
            icon: props.icon,
            label: props.label,
            active: props.active,
            tone: props.tone,
            size: props.size,
            icon_size: props.icon_size,
            round: props.round,
            on_press,
        }));
    }

    /// Emits a read-only progress track bar.
    pub fn progress_track(&mut self, props: ProgressTrack) {
        self.push_node(UiNode::ProgressTrack(props));
    }

    /// Emits an empty-state placeholder without a primary action button.
    pub fn empty_state(&mut self, icon: Icon, message: impl Into<String>) {
        self.push_node(UiNode::EmptyState(EmptyStateProps {
            icon,
            message: message.into(),
            action: None,
        }));
    }

    /// Emits an empty-state placeholder with a primary action button bound to `on_action`.
    pub fn empty_state_with_action(
        &mut self,
        icon: Icon,
        message: impl Into<String>,
        action_label: impl Into<String>,
        on_action: E,
    ) {
        let action_id = self.alloc_action(ActionBinding::Press(on_action));
        self.push_node(UiNode::EmptyState(EmptyStateProps {
            icon,
            message: message.into(),
            action: Some(EmptyAction {
                label: action_label.into(),
                on_action: action_id,
            }),
        }));
    }

    /// Emits a mutually exclusive segmented control.
    pub fn segmented(&mut self, props: Segmented<E>) {
        let on_select = props
            .on_select
            .map(|m| self.alloc_action(ActionBinding::Select(m)));
        self.push_node(UiNode::Segmented(SegmentedProps {
            options: props.options,
            selected: props.selected,
            disabled: props.disabled,
            on_select,
        }));
    }

    /// Emits a host-rendered Now Playing album artwork tile.
    pub fn now_playing_artwork(&mut self, size: f32, radius: Option<f32>) {
        self.push_node(UiNode::NowPlayingArtwork(ArtworkProps { size, radius }));
    }

    /// Emits a typed vector icon node.
    pub fn symbol(&mut self, props: Symbol) {
        self.push_node(UiNode::Symbol(props));
    }

    /// Emits a styled text label node.
    pub fn label(&mut self, props: Label) {
        self.push_node(UiNode::Label(props));
    }

    /// Emits a horizontal flex stack.
    pub fn row(&mut self, props: Stack, f: impl FnOnce(&mut Self)) {
        let children = self.capture_children(f);
        self.push_node(UiNode::Row(StackProps {
            gap: props.gap,
            align: props.align,
            justify: props.justify,
            children,
        }));
    }

    fn push_col(&mut self, props: Stack, max_height: Option<f32>, f: impl FnOnce(&mut Self)) {
        let children = self.capture_children(f);
        self.push_node(UiNode::Col(ColProps {
            gap: props.gap,
            align: props.align,
            justify: props.justify,
            max_height,
            children,
        }));
    }

    /// Emits a vertical flex stack.
    pub fn col(&mut self, props: Stack, f: impl FnOnce(&mut Self)) {
        self.push_col(props, None, f);
    }

    /// Emits a vertically scrollable flex stack capped at `max_height` points.
    pub fn col_scrollable(&mut self, props: Stack, max_height: f32, f: impl FnOnce(&mut Self)) {
        self.push_col(props, Some(max_height), f);
    }

    /// Emits a flexible empty spacer.
    pub fn spacer(&mut self) {
        self.push_node(UiNode::Spacer);
    }

    /// Shorthand for emitting a [`Label`] with `size` and `tone`.
    pub fn text(&mut self, text: impl Into<String>, size: f32, tone: Tone) {
        self.label(Label::new(text).size(size).tone(tone));
    }

    /// Shorthand for emitting a [`Symbol`] with `size` and `tone`.
    pub fn icon(&mut self, icon: Icon, size: f32, tone: Tone) {
        self.symbol(Symbol::new(icon).size(size).tone(tone));
    }

    /// Shorthand for emitting a center-aligned space-between horizontal row.
    pub fn row_between(&mut self, f: impl FnOnce(&mut Self)) {
        self.row(
            Stack::gap(0.0)
                .align(Align::Center)
                .justify(Justify::Between),
            f,
        );
    }
}
