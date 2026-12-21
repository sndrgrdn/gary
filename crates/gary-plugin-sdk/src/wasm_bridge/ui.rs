//! Conversions between SDK [`UiTree`]/[`UiEvent`] and generated WIT `gary:plugin/ui` types.

use crate::domain::{Align, Icon, Justify, Percent, Tone, Weight};
use crate::ui::{DragPhase, PanelTrailing, UiEvent, UiNode, UiTree};

use super::gary::plugin::ui as wit_ui;
use super::helpers::{map_enum, sanitize_scroll_dy};

map_enum!(drag_phase_from_wit: wit_ui::DragPhase => DragPhase {
    Start,
    Move,
    Commit,
    Cancel,
});

map_enum!(tone_to_wit: Tone => wit_ui::Tone {
    Fg,
    FgSecondary,
    FgMuted,
    FgFaint,
    Accent,
    Good,
    Warn,
    Bad,
});

map_enum!(weight_to_wit: Weight => wit_ui::Weight {
    Regular,
    Medium,
    Semibold,
});

map_enum!(align_to_wit: Align => wit_ui::Align {
    Start,
    Center,
    End,
});

map_enum!(justify_to_wit: Justify => wit_ui::Justify {
    Start,
    Center,
    End,
    Between,
});

map_enum!(icon_to_wit: Icon => wit_ui::Icon {
    SpeakerSlash,
    SpeakerWave1,
    SpeakerWave2,
    SpeakerWave3,
    Headphones,
    AirplayAudio,
    BluetoothWave,
    Display,
    Iphone,
    Mic,
    HifiSpeaker,
    Checkmark,
    SunMax,
    SunMin,
    Clock,
    Wifi,
    BatteryFull,
    Warning,
    Settings,
    AntennaSlash,
    Keyboard,
    Mouse,
    Watch,
    Ipad,
    LockShield,
    WifiSlash,
    WifiWarning,
    Refresh,
    MusicNote,
    Play,
    Pause,
    Forward,
    Backward,
    Battery75,
    Battery50,
    Battery25,
    Battery0,
    BatteryCharging,
    Bolt,
    Moon,
    CupSaucer,
    Lock,
    Power,
    RotateCcw,
});

pub(super) fn ui_event_from_wit(ev: wit_ui::UiEvent) -> UiEvent {
    match ev {
        wit_ui::UiEvent::Press(id) => UiEvent::Press(id),
        wit_ui::UiEvent::MiddlePress(id) => UiEvent::MiddlePress(id),
        wit_ui::UiEvent::Scroll(s) => UiEvent::Scroll {
            action: s.action,
            dy: sanitize_scroll_dy(s.dy),
        },
        wit_ui::UiEvent::Toggle(t) => UiEvent::Toggle {
            action: t.action,
            checked: t.checked,
        },
        wit_ui::UiEvent::Change(c) => UiEvent::Change {
            action: c.action,
            value: Percent::clamped(c.value),
            phase: drag_phase_from_wit(c.phase),
        },
        wit_ui::UiEvent::Select(s) => UiEvent::Select {
            action: s.action,
            index: s.index,
        },
    }
}

fn node_to_wit(node: UiNode) -> wit_ui::Node {
    match node {
        UiNode::BarPill(p) => wit_ui::Node::BarPill(wit_ui::BarPillProps {
            label: p.label,
            active: p.active,
            gap: p.gap,
            px: p.px,
            on_press: p.on_press,
            on_middle_press: p.on_middle_press,
            on_scroll: p.on_scroll,
            children: p.children,
        }),
        UiNode::Popover(p) => wit_ui::Node::Popover(wit_ui::PopoverProps {
            width: p.width,
            children: p.children,
        }),
        UiNode::OsdPill(p) => wit_ui::Node::OsdPill(wit_ui::OsdPillProps {
            width: p.width,
            children: p.children,
        }),
        UiNode::PanelHeader(p) => wit_ui::Node::PanelHeader(wit_ui::PanelHeaderProps {
            title: p.title,
            trailing: p.trailing.map(|t| match t {
                PanelTrailing::Subtitle(s) => wit_ui::PanelTrailing::Subtitle(s),
                PanelTrailing::Node(id) => wit_ui::PanelTrailing::Node(id),
            }),
        }),
        UiNode::SectionLabel(s) => wit_ui::Node::SectionLabel(s),
        UiNode::Hairline => wit_ui::Node::Hairline,
        UiNode::ListRow(p) => wit_ui::Node::ListRow(wit_ui::ListRowProps {
            label: p.label,
            icon: p.icon.map(icon_to_wit),
            icon_tone: p.icon_tone.map(tone_to_wit),
            meta: p.meta,
            trailing: p.trailing,
            selected: p.selected,
            disabled: p.disabled,
            on_press: p.on_press,
        }),
        UiNode::Slider(p) => wit_ui::Node::Slider(wit_ui::SliderProps {
            value: p.value.value(),
            label: p.label,
            disabled: p.disabled,
            tone: p.tone.map(tone_to_wit),
            on_change: p.on_change,
        }),
        UiNode::ToggleSwitch(p) => wit_ui::Node::ToggleSwitch(wit_ui::SwitchProps {
            checked: p.checked,
            label: p.label,
            disabled: p.disabled,
            on_toggle: p.on_toggle,
        }),
        UiNode::IconButton(p) => wit_ui::Node::IconButton(wit_ui::IconButtonProps {
            icon: icon_to_wit(p.icon),
            label: p.label,
            active: p.active,
            tone: p.tone.map(tone_to_wit),
            size: p.size,
            icon_size: p.icon_size,
            round: p.round,
            on_press: p.on_press,
        }),
        UiNode::ProgressTrack(p) => wit_ui::Node::ProgressTrack(wit_ui::ProgressTrackProps {
            value: p.value.value(),
            width: p.width,
            muted: p.muted,
            tone: p.tone.map(tone_to_wit),
        }),
        UiNode::EmptyState(p) => wit_ui::Node::EmptyState(wit_ui::EmptyStateProps {
            icon: icon_to_wit(p.icon),
            message: p.message,
            action: p.action.map(|a| wit_ui::EmptyAction {
                label: a.label,
                on_action: a.on_action,
            }),
        }),
        UiNode::Segmented(p) => wit_ui::Node::Segmented(wit_ui::SegmentedProps {
            options: p.options,
            selected: p.selected,
            disabled: p.disabled,
            on_select: p.on_select,
        }),
        UiNode::NowPlayingArtwork(p) => wit_ui::Node::NowPlayingArtwork(wit_ui::ArtworkProps {
            size: p.size,
            radius: p.radius,
        }),
        UiNode::Symbol(p) => wit_ui::Node::Symbol(wit_ui::SymbolProps {
            icon: icon_to_wit(p.icon),
            size: p.size,
            tone: p.tone.map(tone_to_wit),
        }),
        UiNode::Label(p) => wit_ui::Node::Label(wit_ui::LabelProps {
            text: p.text,
            size: p.size,
            weight: p.weight.map(weight_to_wit),
            tone: p.tone.map(tone_to_wit),
            tabular: p.tabular,
            align: p.align.map(align_to_wit),
            width: p.width,
            max_width: p.max_width,
            truncate: p.truncate,
        }),
        UiNode::Row(p) => wit_ui::Node::Row(wit_ui::StackProps {
            gap: p.gap,
            align: p.align.map(align_to_wit),
            justify: p.justify.map(justify_to_wit),
            children: p.children,
        }),
        UiNode::Col(p) => wit_ui::Node::Col(wit_ui::ColProps {
            gap: p.gap,
            align: p.align.map(align_to_wit),
            justify: p.justify.map(justify_to_wit),
            max_height: p.max_height,
            children: p.children,
        }),
        UiNode::Spacer => wit_ui::Node::Spacer,
    }
}

pub(super) fn tree_to_wit(tree: UiTree) -> wit_ui::Tree {
    wit_ui::Tree {
        nodes: tree.nodes.into_iter().map(node_to_wit).collect(),
        root: tree.root,
    }
}
