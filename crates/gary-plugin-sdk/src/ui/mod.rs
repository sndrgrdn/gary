//! Declarative flat-arena UI tree, validation, and ergonomic builders.

mod nodes;
mod props;

pub(crate) use nodes::ActionBinding;
pub use nodes::{
    ActionId, ActionMap, ArtworkProps, BarPillProps, ColProps, DragPhase, EmptyAction,
    EmptyStateProps, IconButtonProps, Label, ListRowProps, MAX_SEGMENTED_OPTIONS, MAX_TREE_DEPTH,
    MAX_TREE_NODES, NodeId, OsdPillProps, PanelHeaderProps, PanelTrailing, PopoverProps,
    ProgressTrack, SegmentedProps, SliderProps, StackProps, SwitchProps, Symbol, UiEvent, UiNode,
    UiTree,
};
use props::SliderBinding;
pub use props::{BarPill, IconButton, ListRow, Segmented, Slider, Stack, Switch};

use crate::domain::{Align, Icon, Justify, Tone};

enum LocalIdCounter {
    Next(u16),
    Exhausted,
}

/// Arena builder accumulating [`UiNode`]s and action bindings during `GaryPlugin::render`.
pub struct Ui<E> {
    nodes: Vec<UiNode>,
    root: Option<NodeId>,
    scopes: Vec<Vec<NodeId>>,
    actions: ActionMap<E>,
    surface_slot: u16,
    local_ids: LocalIdCounter,
}

impl<E: Clone> Ui<E> {
    pub(crate) fn new(surface_slot: u16) -> Self {
        Self {
            nodes: Vec::new(),
            root: None,
            scopes: Vec::new(),
            actions: ActionMap::default(),
            surface_slot,
            local_ids: LocalIdCounter::Next(1),
        }
    }

    pub(crate) fn finish(self) -> Result<(Option<UiTree>, ActionMap<E>), String> {
        if matches!(self.local_ids, LocalIdCounter::Exhausted) {
            return Err("surface action id space exhausted".to_owned());
        }
        let tree = self.root.map(|root| UiTree {
            nodes: self.nodes,
            root,
        });
        Ok((tree, self.actions))
    }

    fn alloc_action(&mut self, binding: ActionBinding<E>) -> ActionId {
        match self.local_ids {
            LocalIdCounter::Next(local) => {
                let id = (u32::from(self.surface_slot) << 16) | u32::from(local);
                self.local_ids = match local.checked_add(1) {
                    Some(next) => LocalIdCounter::Next(next),
                    None => LocalIdCounter::Exhausted,
                };
                self.actions.insert(id, binding);
                id
            }
            LocalIdCounter::Exhausted => 0,
        }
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

    /// Emits a list row without a trailing child node.
    pub fn list_row(&mut self, props: ListRow<E>) {
        let on_press = props
            .on_press
            .map(|e| self.alloc_action(ActionBinding::Press(e)));
        self.push_node(UiNode::ListRow(ListRowProps {
            label: props.label,
            icon: props.icon,
            icon_tone: props.icon_tone,
            meta: props.meta,
            trailing: None,
            selected: props.selected,
            disabled: props.disabled,
            on_press,
        }));
    }

    /// Emits a list row with a trailing child node emitted by `trailing`.
    pub fn list_row_with(&mut self, props: ListRow<E>, trailing: impl FnOnce(&mut Self)) {
        let on_press = props
            .on_press
            .map(|e| self.alloc_action(ActionBinding::Press(e)));
        let trailing_id = self.capture_optional(trailing);
        self.push_node(UiNode::ListRow(ListRowProps {
            label: props.label,
            icon: props.icon,
            icon_tone: props.icon_tone,
            meta: props.meta,
            trailing: trailing_id,
            selected: props.selected,
            disabled: props.disabled,
            on_press,
        }));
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

    /// Emits a vertical flex stack.
    pub fn col(&mut self, props: Stack, f: impl FnOnce(&mut Self)) {
        let children = self.capture_children(f);
        self.push_node(UiNode::Col(ColProps {
            gap: props.gap,
            align: props.align,
            justify: props.justify,
            max_height: None,
            children,
        }));
    }

    /// Emits a vertically scrollable flex stack capped at `max_height` points.
    pub fn col_scrollable(&mut self, props: Stack, max_height: f32, f: impl FnOnce(&mut Self)) {
        let children = self.capture_children(f);
        self.push_node(UiNode::Col(ColProps {
            gap: props.gap,
            align: props.align,
            justify: props.justify,
            max_height: Some(max_height),
            children,
        }));
    }

    /// Shorthand for emitting a vertically scrollable column with spacing `gap` and `max_height`.
    pub fn scroll_col(&mut self, gap: f32, max_height: f32, f: impl FnOnce(&mut Self)) {
        self.col_scrollable(Stack::gap(gap), max_height, f);
    }

    /// Emits a flexible empty spacer.
    pub fn spacer(&mut self) {
        self.push_node(UiNode::Spacer);
    }

    /// Shorthand for emitting a [`Label`] with `size` and `tone`.
    pub fn text(&mut self, text: impl Into<String>, size: f32, tone: Tone) {
        self.label(Label::new(text).size(size).tone(tone));
    }

    /// Shorthand for emitting a muted tabular value readout label.
    pub fn muted_value(&mut self, text: impl Into<String>) {
        self.label(Label::new(text).size(11.0).tone(Tone::FgMuted).tabular());
    }

    /// Shorthand for emitting a [`Symbol`] with `size` and `tone`.
    pub fn icon(&mut self, icon: Icon, size: f32, tone: Tone) {
        self.symbol(Symbol::new(icon).size(size).tone(tone));
    }

    /// Shorthand for emitting a vertical stack with spacing `gap`.
    pub fn col_gap(&mut self, gap: f32, f: impl FnOnce(&mut Self)) {
        self.col(Stack::gap(gap), f);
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

    /// Shorthand for a selectable list row with a trailing checkmark when `selected` is `true`.
    pub fn selectable_row(
        &mut self,
        label: impl Into<String>,
        icon: Icon,
        selected: bool,
        on_press: E,
    ) {
        let row = ListRow::new(label)
            .icon(icon)
            .selected(selected)
            .on_press(on_press);
        if selected {
            self.list_row_with(row, |ui| {
                ui.icon(Icon::Checkmark, 12.0, Tone::Fg);
            });
        } else {
            self.list_row(row);
        }
    }
}
