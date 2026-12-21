//! Declarative flat-arena UI tree, validation, and ergonomic builders.

mod nodes;
mod props;

pub(crate) use nodes::ActionBinding;
pub use nodes::{
    ActionId, ActionMap, ArtworkProps, BarPillProps, DragPhase, EmptyStateProps, IconButtonProps,
    LabelProps, ListRowProps, NodeId, OsdPillProps, PanelHeaderProps, PopoverProps,
    ProgressTrackProps, SegmentedProps, SliderProps, StackProps, SwitchProps, SymbolProps, UiEvent,
    UiNode, UiTree,
};
use props::SliderBinding;
pub use props::{BarPill, IconButton, Label, ListRow, Segmented, Slider, Stack, Switch, Symbol};

use crate::domain::{Align, Icon, Justify, Percent, Tone};

/// Arena builder accumulating [`UiNode`]s and action bindings during `GaryPlugin::render`.
pub struct Ui<E> {
    nodes: Vec<UiNode>,
    root: Option<NodeId>,
    scopes: Vec<Vec<NodeId>>,
    actions: ActionMap<E>,
    next_action_id: ActionId,
}

impl<E: Clone> Ui<E> {
    pub(crate) fn new(next_action_id: ActionId) -> Self {
        Self {
            nodes: Vec::new(),
            root: None,
            scopes: Vec::new(),
            actions: ActionMap::default(),
            next_action_id,
        }
    }

    pub(crate) fn finish(self) -> (Option<UiTree>, ActionMap<E>, ActionId) {
        let tree = self.root.map(|root| UiTree {
            nodes: self.nodes,
            root,
        });
        (tree, self.actions, self.next_action_id)
    }

    fn alloc_action(&mut self, binding: ActionBinding<E>) -> ActionId {
        let id = self.next_action_id;
        self.next_action_id = self.next_action_id.checked_add(1).unwrap_or(1);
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

    pub fn popover(&mut self, width: f32, animate: bool, f: impl FnOnce(&mut Self)) {
        let children = self.capture_children(f);
        self.push_node(UiNode::Popover(PopoverProps {
            width,
            animate,
            children,
        }));
    }

    pub fn osd_pill(&mut self, width: f32, f: impl FnOnce(&mut Self)) {
        let children = self.capture_children(f);
        self.push_node(UiNode::OsdPill(OsdPillProps { width, children }));
    }

    pub fn panel_header(&mut self, title: impl Into<String>, subtitle: Option<String>) {
        self.push_node(UiNode::PanelHeader(PanelHeaderProps {
            title: title.into(),
            subtitle,
            trailing: None,
        }));
    }

    pub fn panel_header_with(
        &mut self,
        title: impl Into<String>,
        subtitle: Option<String>,
        trailing: impl FnOnce(&mut Self),
    ) {
        let trailing_id = self.capture_optional(trailing);
        self.push_node(UiNode::PanelHeader(PanelHeaderProps {
            title: title.into(),
            subtitle,
            trailing: trailing_id,
        }));
    }

    pub fn section_label(&mut self, text: impl Into<String>) {
        self.push_node(UiNode::SectionLabel(text.into()));
    }

    pub fn hairline(&mut self) {
        self.push_node(UiNode::Hairline);
    }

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

    pub fn progress_track(&mut self, value: Percent, width: f32, muted: bool, tone: Option<Tone>) {
        self.push_node(UiNode::ProgressTrack(ProgressTrackProps {
            value,
            width,
            muted,
            tone,
        }));
    }

    pub fn empty_state(&mut self, icon: Icon, message: impl Into<String>) {
        self.push_node(UiNode::EmptyState(EmptyStateProps {
            icon,
            message: message.into(),
            action_label: None,
            on_action: None,
        }));
    }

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

    pub fn now_playing_artwork(&mut self, size: f32, radius: Option<f32>) {
        self.push_node(UiNode::NowPlayingArtwork(ArtworkProps { size, radius }));
    }

    pub fn symbol(&mut self, props: Symbol) {
        self.push_node(UiNode::Symbol(SymbolProps {
            icon: props.icon,
            size: props.size,
            tone: props.tone,
        }));
    }

    pub fn label(&mut self, props: Label) {
        self.push_node(UiNode::Label(LabelProps {
            text: props.text,
            size: props.size,
            weight: props.weight,
            tone: props.tone,
            tabular: props.tabular,
            align: props.align,
            width: props.width,
            truncate: props.truncate,
        }));
    }

    pub fn row(&mut self, props: Stack, f: impl FnOnce(&mut Self)) {
        let children = self.capture_children(f);
        self.push_node(UiNode::Row(StackProps {
            gap: props.gap,
            align: props.align,
            justify: props.justify,
            children,
        }));
    }

    pub fn col(&mut self, props: Stack, f: impl FnOnce(&mut Self)) {
        let children = self.capture_children(f);
        self.push_node(UiNode::Col(StackProps {
            gap: props.gap,
            align: props.align,
            justify: props.justify,
            children,
        }));
    }

    pub fn spacer(&mut self) {
        self.push_node(UiNode::Spacer);
    }

    pub fn text(&mut self, text: impl Into<String>, size: f32, tone: Tone) {
        self.label(Label::new(text).size(size).tone(tone));
    }

    pub fn muted_value(&mut self, text: impl Into<String>) {
        self.label(Label::new(text).size(11.0).tone(Tone::FgMuted).tabular());
    }

    pub fn icon(&mut self, icon: Icon, size: f32, tone: Tone) {
        self.symbol(Symbol::new(icon).size(size).tone(tone));
    }

    pub fn col_gap(&mut self, gap: f32, f: impl FnOnce(&mut Self)) {
        self.col(Stack::gap(gap), f);
    }

    pub fn row_between(&mut self, f: impl FnOnce(&mut Self)) {
        self.row(
            Stack::gap(0.0)
                .align(Align::Center)
                .justify(Justify::Between),
            f,
        );
    }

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
