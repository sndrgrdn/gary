//! Flat-arena UI node types, validation, events, and action maps.

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::domain::{Align, Icon, Justify, Percent, Tone, Weight};

const MAX_TREE_DEPTH: usize = 64;

/// Index into [`UiTree::nodes`].
pub type NodeId = u32;

/// Identifier linking a UI control to a callback in [`ActionMap`].
pub type ActionId = u32;

#[derive(Clone, Debug, PartialEq)]
pub struct SymbolProps {
    pub icon: Icon,
    pub size: Option<f32>,
    pub tone: Option<Tone>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LabelProps {
    pub text: String,
    pub size: Option<f32>,
    pub weight: Option<Weight>,
    pub tone: Option<Tone>,
    pub tabular: bool,
    pub align: Option<Align>,
    pub width: Option<f32>,
    pub truncate: bool,
}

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

#[derive(Clone, Debug, PartialEq)]
pub struct PopoverProps {
    pub width: f32,
    pub animate: bool,
    pub children: Vec<NodeId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OsdPillProps {
    pub width: f32,
    pub children: Vec<NodeId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PanelHeaderProps {
    pub title: String,
    pub subtitle: Option<String>,
    pub trailing: Option<NodeId>,
}

#[derive(Clone, Debug, PartialEq)]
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

#[derive(Clone, Debug, PartialEq)]
pub struct SliderProps {
    pub value: Percent,
    pub label: String,
    pub disabled: bool,
    pub tone: Option<Tone>,
    pub on_change: Option<ActionId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SwitchProps {
    pub checked: bool,
    pub label: String,
    pub disabled: bool,
    pub on_toggle: Option<ActionId>,
}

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

#[derive(Clone, Debug, PartialEq)]
pub struct ProgressTrackProps {
    pub value: Percent,
    pub width: f32,
    pub muted: bool,
    pub tone: Option<Tone>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EmptyStateProps {
    pub icon: Icon,
    pub message: String,
    pub action_label: Option<String>,
    pub on_action: Option<ActionId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StackProps {
    pub gap: f32,
    pub align: Option<Align>,
    pub justify: Option<Justify>,
    pub children: Vec<NodeId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SegmentedProps {
    pub options: Vec<String>,
    pub selected: u32,
    pub disabled: bool,
    pub on_select: Option<ActionId>,
}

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
    ProgressTrack(ProgressTrackProps),
    EmptyState(EmptyStateProps),
    Segmented(SegmentedProps),
    NowPlayingArtwork(ArtworkProps),
    Symbol(SymbolProps),
    Label(LabelProps),
    Row(StackProps),
    Col(StackProps),
    Spacer,
}

/// Validated flat-arena UI tree emitted by a plugin surface render.
#[derive(Clone, Debug, PartialEq)]
pub struct UiTree {
    pub nodes: Vec<UiNode>,
    pub root: NodeId,
}

impl UiTree {
    pub fn validate(&self) -> Result<(), String> {
        let len = self.nodes.len();
        if len == 0 {
            return Err("ui tree has no nodes".to_owned());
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
            2 => return Ok(()),
            1 => return Err(format!("cycle detected at node {id}")),
            _ => *mark = 1,
        }

        let next_depth = depth.saturating_add(1);
        let children: &[NodeId] = match node {
            UiNode::BarPill(p) => {
                if p.label.trim().is_empty() {
                    return Err("bar pill requires non-empty accessibility label".to_owned());
                }
                &p.children
            }
            UiNode::Popover(p) => &p.children,
            UiNode::OsdPill(p) => &p.children,
            UiNode::PanelHeader(p) => {
                if let Some(trailing) = p.trailing {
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
                &[]
            }
            UiNode::Row(p) | UiNode::Col(p) => &p.children,
            UiNode::SectionLabel(_)
            | UiNode::Hairline
            | UiNode::ProgressTrack(_)
            | UiNode::EmptyState(_)
            | UiNode::Segmented(_)
            | UiNode::NowPlayingArtwork(_)
            | UiNode::Symbol(_)
            | UiNode::Label(_)
            | UiNode::Spacer => &[],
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

    #[must_use]
    pub fn resolve(&self, ev: UiEvent) -> Option<E> {
        let id = match ev {
            UiEvent::Press(id)
            | UiEvent::MiddlePress(id)
            | UiEvent::Scroll { action: id, .. }
            | UiEvent::Toggle { action: id, .. }
            | UiEvent::Change { action: id, .. }
            | UiEvent::Select { action: id, .. } => id,
        };
        match (ev, self.bindings.get(&id)?) {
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
            _ => None,
        }
    }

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
