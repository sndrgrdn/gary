//! Recursive UI node types, events, and action maps.

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::scalars::{Align, Icon, Justify, Percent, Tone, Weight};

/// Maximum allowed nesting depth from the root node when lowering.
pub const MAX_TREE_DEPTH: usize = 64;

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
    pub marquee: bool,
    pub pill: bool,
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
            marquee: false,
            pill: false,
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

    /// Scrolls overflowing text continuously in a marquee ticker.
    #[must_use]
    pub const fn marquee(mut self) -> Self {
        self.marquee = true;
        self
    }

    /// Highlights the label inside a rounded accent pill (e.g. calendar today cell).
    #[must_use]
    pub const fn pill(mut self, pill: bool) -> Self {
        self.pill = pill;
        self
    }
}

/// Properties for a menu bar item container.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuBarItemProps {
    pub label: String,
    pub active: bool,
    pub gap: Option<f32>,
    pub px: Option<f32>,
    pub on_press: Option<ActionId>,
    pub on_middle_press: Option<ActionId>,
    pub on_scroll: Option<ActionId>,
    pub children: Vec<UiNode>,
}

/// Properties for a panel surface container.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelProps {
    pub width: f32,
    pub children: Vec<UiNode>,
}

/// Properties for an on-screen display container.
#[derive(Clone, Debug, PartialEq)]
pub struct OsdProps {
    pub width: f32,
    pub children: Vec<UiNode>,
}

/// Mutually exclusive trailing content in a [`PanelHeaderProps`].
#[derive(Clone, Debug, PartialEq)]
pub enum PanelTrailing {
    Subtitle(String),
    Node(Box<UiNode>),
}

/// Properties for a panel header row.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelHeaderProps {
    pub title: String,
    pub trailing: Option<PanelTrailing>,
}

/// Properties for an interactive panel list row.
#[derive(Clone, Debug, PartialEq)]
pub struct ListRowProps {
    pub label: String,
    pub icon: Option<Icon>,
    pub icon_tone: Option<Tone>,
    pub meta: Option<String>,
    pub trailing: Option<Box<UiNode>>,
    pub selected: bool,
    pub disabled: bool,
    pub on_press: Option<ActionId>,
}

/// Properties for a continuous slider control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SliderProps {
    pub value: Percent,
    pub label: String,
    pub disabled: bool,
    pub tone: Option<Tone>,
    pub on_change: Option<ActionId>,
}

/// Properties for a boolean toggle switch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchProps {
    pub checked: bool,
    pub label: String,
    pub disabled: bool,
    pub on_toggle: Option<ActionId>,
}

/// Properties for a square or circular icon button.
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
    pub marker: Option<Percent>,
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
            marker: None,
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

    /// Draws an even-pace vertical tick mark at `marker` across the track.
    #[must_use]
    pub const fn marker(mut self, marker: Percent) -> Self {
        self.marker = Some(marker);
        self
    }
}

/// Action button attached to an [`EmptyStateProps`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmptyAction {
    pub label: String,
    pub on_action: ActionId,
}

/// Properties for an empty-state placeholder view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmptyStateProps {
    pub icon: Icon,
    pub message: String,
    pub action: Option<EmptyAction>,
}

/// Properties for a horizontal flex stack.
#[derive(Clone, Debug, PartialEq)]
pub struct StackProps {
    pub gap: f32,
    pub align: Option<Align>,
    pub justify: Option<Justify>,
    pub children: Vec<UiNode>,
}

/// Properties for a vertical flex stack with optional vertical scroll cap.
#[derive(Clone, Debug, PartialEq)]
pub struct ColProps {
    pub gap: f32,
    pub align: Option<Align>,
    pub justify: Option<Justify>,
    pub max_height: Option<f32>,
    pub children: Vec<UiNode>,
}

/// Properties for a mutually exclusive segmented control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SegmentedProps {
    pub options: Vec<String>,
    pub selected: u32,
    pub disabled: bool,
    pub on_select: Option<ActionId>,
}

/// Properties for a Now Playing album artwork placeholder.
#[derive(Clone, Debug, PartialEq)]
pub struct ArtworkProps {
    pub size: f32,
    pub radius: Option<f32>,
}

/// Properties for a smooth sparkline curve.
#[derive(Clone, Debug, PartialEq)]
pub struct SparklineProps {
    pub values: Vec<f32>,
    pub width: f32,
    pub height: f32,
}

/// One node in a recursive [`UiTree`].
#[derive(Clone, Debug, PartialEq)]
pub enum UiNode {
    MenuBarItem(MenuBarItemProps),
    Panel(PanelProps),
    Osd(OsdProps),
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
    Sparkline(SparklineProps),
    Symbol(Symbol),
    Label(Label),
    Row(StackProps),
    Col(ColProps),
    Spacer,
}

/// Root node of a rendered plugin surface tree.
pub type UiTree = UiNode;

impl UiNode {
    /// Walks this node and its descendants in pre-order, returning the first `Some` result.
    pub fn find_map<R>(&self, f: &mut impl FnMut(&Self) -> Option<R>) -> Option<R> {
        if let Some(hit) = f(self) {
            return Some(hit);
        }
        match self {
            Self::MenuBarItem(p) => p.children.iter().find_map(|c| c.find_map(f)),
            Self::Panel(p) => p.children.iter().find_map(|c| c.find_map(f)),
            Self::Osd(p) => p.children.iter().find_map(|c| c.find_map(f)),
            Self::Row(p) => p.children.iter().find_map(|c| c.find_map(f)),
            Self::Col(p) => p.children.iter().find_map(|c| c.find_map(f)),
            Self::PanelHeader(p) => match &p.trailing {
                Some(PanelTrailing::Node(child)) => child.find_map(f),
                Some(PanelTrailing::Subtitle(_)) | None => None,
            },
            Self::ListRow(p) => p.trailing.as_deref().and_then(|child| child.find_map(f)),
            Self::SectionLabel(_)
            | Self::Hairline
            | Self::Slider(_)
            | Self::ToggleSwitch(_)
            | Self::IconButton(_)
            | Self::ProgressTrack(_)
            | Self::EmptyState(_)
            | Self::Segmented(_)
            | Self::NowPlayingArtwork(_)
            | Self::Sparkline(_)
            | Self::Symbol(_)
            | Self::Label(_)
            | Self::Spacer => None,
        }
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
