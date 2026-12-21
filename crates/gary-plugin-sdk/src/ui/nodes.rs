//! Flat-arena UI node types, validation, events, and action maps.

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::scalars::{Align, Icon, Justify, Percent, Tone, Weight};

/// Maximum allowed nesting depth from the root node.
pub const MAX_TREE_DEPTH: usize = 64;

/// Maximum allowed node count in a single [`UiTree`].
pub const MAX_TREE_NODES: usize = 1024;

/// Maximum allowed option count in a [`SegmentedProps`] control.
pub const MAX_SEGMENTED_OPTIONS: usize = 32;

/// Index into [`UiTree::nodes`].
pub type NodeId = u32;

/// Identifier linking a UI control to a callback in [`ActionMap`].
pub type ActionId = u32;

/// Typed vector icon node and fluent builder.
#[derive(Clone, Debug, PartialEq)]
pub struct Symbol {
    pub icon: Icon,
    pub size: Option<f32>,
    pub tone: Option<Tone>,
}

impl Symbol {
    /// Creates a [`Symbol`] for `icon` with default size and tone.
    #[must_use]
    pub const fn new(icon: Icon) -> Self {
        Self {
            icon,
            size: None,
            tone: None,
        }
    }

    /// Sets the icon point size.
    #[must_use]
    pub const fn size(mut self, size: f32) -> Self {
        self.size = Some(size);
        self
    }

    /// Sets the semantic color tone.
    #[must_use]
    pub const fn tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }
}

/// Styled text label node and fluent builder.
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub text: String,
    pub size: Option<f32>,
    pub weight: Option<Weight>,
    pub tone: Option<Tone>,
    pub tabular: bool,
    pub align: Option<Align>,
    pub width: Option<f32>,
    pub max_width: Option<f32>,
    pub truncate: bool,
}

impl Label {
    /// Creates a [`Label`] with default typography settings.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            size: None,
            weight: None,
            tone: None,
            tabular: false,
            align: None,
            width: None,
            max_width: None,
            truncate: false,
        }
    }

    /// Sets the font size in points.
    #[must_use]
    pub const fn size(mut self, size: f32) -> Self {
        self.size = Some(size);
        self
    }

    /// Sets the font weight.
    #[must_use]
    pub const fn weight(mut self, weight: Weight) -> Self {
        self.weight = Some(weight);
        self
    }

    /// Sets the semantic text color tone.
    #[must_use]
    pub const fn tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }

    /// Enables tabular (monospaced) digits.
    #[must_use]
    pub const fn tabular(mut self) -> Self {
        self.tabular = true;
        self
    }

    /// Sets horizontal text alignment.
    #[must_use]
    pub const fn align(mut self, align: Align) -> Self {
        self.align = Some(align);
        self
    }

    /// Fixes the label width in points.
    #[must_use]
    pub const fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Caps the label width in points without reserving fixed width.
    #[must_use]
    pub const fn max_width(mut self, max_width: f32) -> Self {
        self.max_width = Some(max_width);
        self
    }

    /// Truncates overflowing text with an ellipsis.
    #[must_use]
    pub const fn truncate(mut self) -> Self {
        self.truncate = true;
        self
    }
}

/// Wire properties for a menu-bar pill container.
#[derive(Clone, Debug, PartialEq)]
pub struct BarPillProps {
    pub label: String,
    pub active: bool,
    pub gap: Option<f32>,
    pub px: Option<f32>,
    pub on_press: Option<ActionId>,
    pub on_middle_press: Option<ActionId>,
    pub on_scroll: Option<ActionId>,
    pub children: Vec<NodeId>,
}

/// Wire properties for a popover surface container.
#[derive(Clone, Debug, PartialEq)]
pub struct PopoverProps {
    pub width: f32,
    pub children: Vec<NodeId>,
}

/// Wire properties for an on-screen display pill container.
#[derive(Clone, Debug, PartialEq)]
pub struct OsdPillProps {
    pub width: f32,
    pub children: Vec<NodeId>,
}

/// Mutually exclusive trailing content in a [`PanelHeaderProps`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelTrailing {
    Subtitle(String),
    Node(NodeId),
}

/// Wire properties for a panel header row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanelHeaderProps {
    pub title: String,
    pub trailing: Option<PanelTrailing>,
}

/// Wire properties for an interactive popover list row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListRowProps {
    pub label: String,
    pub icon: Option<Icon>,
    pub icon_tone: Option<Tone>,
    pub meta: Option<String>,
    pub trailing: Option<NodeId>,
    pub selected: bool,
    pub disabled: bool,
    pub on_press: Option<ActionId>,
}

/// Wire properties for a continuous slider control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SliderProps {
    pub value: Percent,
    pub label: String,
    pub disabled: bool,
    pub tone: Option<Tone>,
    pub on_change: Option<ActionId>,
}

/// Wire properties for a boolean toggle switch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchProps {
    pub checked: bool,
    pub label: String,
    pub disabled: bool,
    pub on_toggle: Option<ActionId>,
}

/// Wire properties for a square or circular icon button.
#[derive(Clone, Debug, PartialEq)]
pub struct IconButtonProps {
    pub icon: Icon,
    pub label: String,
    pub active: bool,
    pub tone: Option<Tone>,
    pub size: Option<f32>,
    pub icon_size: Option<f32>,
    pub round: bool,
    pub on_press: Option<ActionId>,
}

/// Read-only progress track bar node and fluent builder.
#[derive(Clone, Debug, PartialEq)]
pub struct ProgressTrack {
    pub value: Percent,
    pub width: Option<f32>,
    pub muted: bool,
    pub tone: Option<Tone>,
}

impl ProgressTrack {
    /// Creates a full-width progress track at `value`.
    #[must_use]
    pub const fn new(value: Percent) -> Self {
        Self {
            value,
            width: None,
            muted: false,
            tone: None,
        }
    }

    /// Sets an explicit track width in points (defaults to full width when omitted).
    #[must_use]
    pub const fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Renders the track in its dimmed muted style.
    #[must_use]
    pub const fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    /// Overrides the filled track tone.
    #[must_use]
    pub const fn tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }
}

/// Action button attached to an [`EmptyStateProps`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmptyAction {
    pub label: String,
    pub on_action: ActionId,
}

/// Wire properties for an empty-state placeholder view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmptyStateProps {
    pub icon: Icon,
    pub message: String,
    pub action: Option<EmptyAction>,
}

/// Wire properties for a horizontal flex stack.
#[derive(Clone, Debug, PartialEq)]
pub struct StackProps {
    pub gap: f32,
    pub align: Option<Align>,
    pub justify: Option<Justify>,
    pub children: Vec<NodeId>,
}

/// Wire properties for a vertical flex stack with optional vertical scroll cap.
#[derive(Clone, Debug, PartialEq)]
pub struct ColProps {
    pub gap: f32,
    pub align: Option<Align>,
    pub justify: Option<Justify>,
    pub max_height: Option<f32>,
    pub children: Vec<NodeId>,
}

/// Wire properties for a mutually exclusive segmented control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SegmentedProps {
    pub options: Vec<String>,
    pub selected: u32,
    pub disabled: bool,
    pub on_select: Option<ActionId>,
}

/// Wire properties for a Now Playing album artwork placeholder.
#[derive(Clone, Debug, PartialEq)]
pub struct ArtworkProps {
    pub size: f32,
    pub radius: Option<f32>,
}

/// One node in a flat-arena [`UiTree`].
#[derive(Clone, Debug, PartialEq)]
pub enum UiNode {
    BarPill(BarPillProps),
    Popover(PopoverProps),
    OsdPill(OsdPillProps),
    PanelHeader(PanelHeaderProps),
    SectionLabel(String),
    Hairline,
    ListRow(ListRowProps),
    Slider(SliderProps),
    ToggleSwitch(SwitchProps),
    IconButton(IconButtonProps),
    ProgressTrack(ProgressTrack),
    EmptyState(EmptyStateProps),
    Segmented(SegmentedProps),
    NowPlayingArtwork(ArtworkProps),
    Symbol(Symbol),
    Label(Label),
    Row(StackProps),
    Col(ColProps),
    Spacer,
}

/// Validated flat-arena UI tree emitted by a plugin surface render.
#[derive(Clone, Debug, PartialEq)]
pub struct UiTree {
    pub nodes: Vec<UiNode>,
    pub root: NodeId,
}

fn validate_non_neg_f32(field: &str, value: f32) -> Result<(), String> {
    if !value.is_finite() || value < 0.0 {
        return Err(format!("{field} must be finite and >= 0.0, got {value}"));
    }
    Ok(())
}

fn validate_opt_non_neg_f32(field: &str, value: Option<f32>) -> Result<(), String> {
    if let Some(v) = value {
        validate_non_neg_f32(field, v)?;
    }
    Ok(())
}

fn validate_opt_pos_f32(field: &str, value: Option<f32>) -> Result<(), String> {
    if let Some(v) = value
        && (!v.is_finite() || v <= 0.0)
    {
        return Err(format!("{field} must be finite and > 0.0, got {v}"));
    }
    Ok(())
}

impl UiTree {
    /// Validates structural tree invariants, bounds, floats, accessibility labels, and controls.
    pub fn validate(&self) -> Result<(), String> {
        let len = self.nodes.len();
        if len == 0 {
            return Err("ui tree has no nodes".to_owned());
        }
        if len > MAX_TREE_NODES {
            return Err(format!(
                "ui tree node count {len} exceeded limit ({MAX_TREE_NODES})"
            ));
        }
        if (self.root as usize) >= len {
            return Err(format!("root node {} out of bounds (len={len})", self.root));
        }

        let mut marks = vec![0u8; len];
        self.validate_node(self.root, 0, &mut marks)
    }

    fn validate_node(&self, id: NodeId, depth: usize, marks: &mut [u8]) -> Result<(), String> {
        if depth > MAX_TREE_DEPTH {
            return Err(format!(
                "ui tree nesting exceeded depth limit ({MAX_TREE_DEPTH})"
            ));
        }
        let (Some(node), Some(mark)) = (self.nodes.get(id as usize), marks.get_mut(id as usize))
        else {
            return Err(format!(
                "child node {id} out of bounds (len={})",
                self.nodes.len()
            ));
        };
        match *mark {
            1 => return Err(format!("cycle detected at node {id}")),
            2.. => {
                return Err(format!("shared node {id} violates strict tree invariant"));
            }
            0 => *mark = 1,
        }

        let next_depth = depth.saturating_add(1);
        let children: &[NodeId] = match node {
            UiNode::BarPill(p) => {
                if p.label.trim().is_empty() {
                    return Err("bar pill requires non-empty accessibility label".to_owned());
                }
                validate_opt_non_neg_f32("bar_pill.gap", p.gap)?;
                validate_opt_non_neg_f32("bar_pill.px", p.px)?;
                &p.children
            }
            UiNode::Popover(p) => {
                validate_non_neg_f32("popover.width", p.width)?;
                &p.children
            }
            UiNode::OsdPill(p) => {
                validate_non_neg_f32("osd_pill.width", p.width)?;
                &p.children
            }
            UiNode::PanelHeader(p) => {
                if let Some(PanelTrailing::Node(trailing)) = p.trailing {
                    self.validate_node(trailing, next_depth, marks)?;
                }
                &[]
            }
            UiNode::ListRow(p) => {
                if let Some(trailing) = p.trailing {
                    self.validate_node(trailing, next_depth, marks)?;
                }
                &[]
            }
            UiNode::Slider(p) => {
                if p.label.trim().is_empty() {
                    return Err("slider requires non-empty accessibility label".to_owned());
                }
                &[]
            }
            UiNode::ToggleSwitch(p) => {
                if p.label.trim().is_empty() {
                    return Err("toggle switch requires non-empty accessibility label".to_owned());
                }
                &[]
            }
            UiNode::IconButton(p) => {
                if p.label.trim().is_empty() {
                    return Err("icon button requires non-empty accessibility label".to_owned());
                }
                validate_opt_non_neg_f32("icon_button.size", p.size)?;
                validate_opt_non_neg_f32("icon_button.icon_size", p.icon_size)?;
                &[]
            }
            UiNode::ProgressTrack(p) => {
                validate_opt_non_neg_f32("progress_track.width", p.width)?;
                &[]
            }
            UiNode::EmptyState(p) => {
                if let Some(action) = &p.action
                    && action.label.trim().is_empty()
                {
                    return Err("empty state action requires non-empty label".to_owned());
                }
                &[]
            }
            UiNode::Segmented(p) => {
                if p.options.is_empty() {
                    return Err("segmented control requires at least one option".to_owned());
                }
                if p.options.len() > MAX_SEGMENTED_OPTIONS {
                    return Err(format!(
                        "segmented control option count {} exceeded limit ({MAX_SEGMENTED_OPTIONS})",
                        p.options.len()
                    ));
                }
                if p.options.iter().any(|opt| opt.trim().is_empty()) {
                    return Err("segmented control options must be non-blank".to_owned());
                }
                if (p.selected as usize) >= p.options.len() {
                    return Err(format!(
                        "segmented control selected index {} out of bounds (len={})",
                        p.selected,
                        p.options.len()
                    ));
                }
                &[]
            }
            UiNode::NowPlayingArtwork(p) => {
                validate_non_neg_f32("artwork.size", p.size)?;
                validate_opt_non_neg_f32("artwork.radius", p.radius)?;
                &[]
            }
            UiNode::Symbol(p) => {
                validate_opt_non_neg_f32("symbol.size", p.size)?;
                &[]
            }
            UiNode::Label(p) => {
                validate_opt_non_neg_f32("label.size", p.size)?;
                validate_opt_non_neg_f32("label.width", p.width)?;
                validate_opt_pos_f32("label.max_width", p.max_width)?;
                &[]
            }
            UiNode::Row(p) => {
                validate_non_neg_f32("stack.gap", p.gap)?;
                &p.children
            }
            UiNode::Col(p) => {
                validate_non_neg_f32("col.gap", p.gap)?;
                validate_opt_pos_f32("col.max_height", p.max_height)?;
                &p.children
            }
            UiNode::SectionLabel(_) | UiNode::Hairline | UiNode::Spacer => &[],
        };
        for child in children {
            self.validate_node(*child, next_depth, marks)?;
        }

        if let Some(mark) = marks.get_mut(id as usize) {
            *mark = 2;
        }
        Ok(())
    }
}

/// Lifecycle phase for continuous slider drag interactions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragPhase {
    Start,
    Move,
    Commit,
    Cancel,
}

/// Interactive event sent by the host back into a plugin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UiEvent {
    Press(ActionId),
    MiddlePress(ActionId),
    Scroll {
        action: ActionId,
        dy: f32,
    },
    Toggle {
        action: ActionId,
        checked: bool,
    },
    Change {
        action: ActionId,
        value: Percent,
        phase: DragPhase,
    },
    Select {
        action: ActionId,
        index: u32,
    },
}

impl UiEvent {
    pub(crate) const fn action_id(self) -> ActionId {
        match self {
            Self::Press(id)
            | Self::MiddlePress(id)
            | Self::Scroll { action: id, .. }
            | Self::Toggle { action: id, .. }
            | Self::Change { action: id, .. }
            | Self::Select { action: id, .. } => id,
        }
    }
}

/// Event mapping stored per [`ActionId`].
#[derive(Clone)]
pub(crate) enum ActionBinding<E> {
    Press(E),
    MiddlePress(E),
    Scroll(Rc<dyn Fn(f32) -> E>),
    Toggle(Rc<dyn Fn(bool) -> E>),
    Change(Rc<dyn Fn(Percent) -> E>),
    Drag(Rc<dyn Fn(Percent, DragPhase) -> E>),
    Select(Rc<dyn Fn(u32) -> E>),
}

/// Per-surface table resolving host [`UiEvent`]s into plugin events.
#[derive(Clone)]
pub struct ActionMap<E> {
    bindings: BTreeMap<ActionId, ActionBinding<E>>,
}

impl<E> Default for ActionMap<E> {
    fn default() -> Self {
        Self {
            bindings: BTreeMap::new(),
        }
    }
}

impl<E: Clone> ActionMap<E> {
    pub(crate) fn insert(&mut self, id: ActionId, binding: ActionBinding<E>) {
        self.bindings.insert(id, binding);
    }

    /// Resolves `ev` into a plugin event when its action id and event kind match a binding.
    #[must_use]
    pub fn resolve(&self, ev: UiEvent) -> Option<E> {
        let binding = self.bindings.get(&ev.action_id())?;
        match (ev, binding) {
            (UiEvent::Press(_), ActionBinding::Press(e))
            | (UiEvent::MiddlePress(_), ActionBinding::MiddlePress(e)) => Some(e.clone()),
            (UiEvent::Scroll { dy, .. }, ActionBinding::Scroll(f)) => Some(f(dy)),
            (UiEvent::Toggle { checked, .. }, ActionBinding::Toggle(f)) => Some(f(checked)),
            (UiEvent::Change { value, phase, .. }, ActionBinding::Change(f)) => match phase {
                DragPhase::Start | DragPhase::Move | DragPhase::Commit => Some(f(value)),
                DragPhase::Cancel => None,
            },
            (UiEvent::Change { value, phase, .. }, ActionBinding::Drag(f)) => Some(f(value, phase)),
            (UiEvent::Select { index, .. }, ActionBinding::Select(f)) => Some(f(index)),
            (
                UiEvent::Press(_),
                ActionBinding::MiddlePress(_)
                | ActionBinding::Scroll(_)
                | ActionBinding::Toggle(_)
                | ActionBinding::Change(_)
                | ActionBinding::Drag(_)
                | ActionBinding::Select(_),
            )
            | (
                UiEvent::MiddlePress(_),
                ActionBinding::Press(_)
                | ActionBinding::Scroll(_)
                | ActionBinding::Toggle(_)
                | ActionBinding::Change(_)
                | ActionBinding::Drag(_)
                | ActionBinding::Select(_),
            )
            | (
                UiEvent::Scroll { .. },
                ActionBinding::Press(_)
                | ActionBinding::MiddlePress(_)
                | ActionBinding::Toggle(_)
                | ActionBinding::Change(_)
                | ActionBinding::Drag(_)
                | ActionBinding::Select(_),
            )
            | (
                UiEvent::Toggle { .. },
                ActionBinding::Press(_)
                | ActionBinding::MiddlePress(_)
                | ActionBinding::Scroll(_)
                | ActionBinding::Change(_)
                | ActionBinding::Drag(_)
                | ActionBinding::Select(_),
            )
            | (
                UiEvent::Change { .. },
                ActionBinding::Press(_)
                | ActionBinding::MiddlePress(_)
                | ActionBinding::Scroll(_)
                | ActionBinding::Toggle(_)
                | ActionBinding::Select(_),
            )
            | (
                UiEvent::Select { .. },
                ActionBinding::Press(_)
                | ActionBinding::MiddlePress(_)
                | ActionBinding::Scroll(_)
                | ActionBinding::Toggle(_)
                | ActionBinding::Change(_)
                | ActionBinding::Drag(_),
            ) => None,
        }
    }

    /// Returns one representative [`UiEvent`] per registered action binding.
    #[must_use]
    pub fn registered_events(&self) -> Vec<UiEvent> {
        self.bindings
            .iter()
            .map(|(id, binding)| match binding {
                ActionBinding::Press(_) => UiEvent::Press(*id),
                ActionBinding::MiddlePress(_) => UiEvent::MiddlePress(*id),
                ActionBinding::Scroll(_) => UiEvent::Scroll {
                    action: *id,
                    dy: 1.0,
                },
                ActionBinding::Toggle(_) => UiEvent::Toggle {
                    action: *id,
                    checked: true,
                },
                ActionBinding::Change(_) | ActionBinding::Drag(_) => UiEvent::Change {
                    action: *id,
                    value: Percent::clamped(0.5),
                    phase: DragPhase::Commit,
                },
                ActionBinding::Select(_) => UiEvent::Select {
                    action: *id,
                    index: 0,
                },
            })
            .collect()
    }
}
