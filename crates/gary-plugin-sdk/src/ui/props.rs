//! Fluent builder structs passed into [`super::Ui`] methods.

use std::rc::Rc;

use crate::domain::{Align, Icon, Justify, Percent, Tone, Weight};
use crate::ui::DragPhase;

/// Builder for a menu-bar pill container.
pub struct BarPill<E> {
    pub(crate) label: String,
    pub(crate) active: bool,
    pub(crate) gap: Option<f32>,
    pub(crate) px: Option<f32>,
    pub(crate) on_press: Option<E>,
    pub(crate) on_middle_press: Option<E>,
    pub(crate) on_scroll: Option<Rc<dyn Fn(f32) -> E>>,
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
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    #[must_use]
    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = Some(gap);
        self
    }

    #[must_use]
    pub fn px(mut self, px: f32) -> Self {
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

/// Builder for a styled text label.
pub struct Label {
    pub(crate) text: String,
    pub(crate) size: Option<f32>,
    pub(crate) weight: Option<Weight>,
    pub(crate) tone: Option<Tone>,
    pub(crate) tabular: bool,
    pub(crate) align: Option<Align>,
    pub(crate) width: Option<f32>,
    pub(crate) truncate: bool,
}

impl Label {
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
            truncate: false,
        }
    }

    #[must_use]
    pub fn size(mut self, size: f32) -> Self {
        self.size = Some(size);
        self
    }

    #[must_use]
    pub fn weight(mut self, weight: Weight) -> Self {
        self.weight = Some(weight);
        self
    }

    #[must_use]
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }

    #[must_use]
    pub fn tabular(mut self) -> Self {
        self.tabular = true;
        self
    }

    #[must_use]
    pub fn align(mut self, align: Align) -> Self {
        self.align = Some(align);
        self
    }

    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    #[must_use]
    pub fn truncate(mut self) -> Self {
        self.truncate = true;
        self
    }
}

/// Builder for a typed vector icon.
pub struct Symbol {
    pub(crate) icon: Icon,
    pub(crate) size: Option<f32>,
    pub(crate) tone: Option<Tone>,
}

impl Symbol {
    #[must_use]
    pub const fn new(icon: Icon) -> Self {
        Self {
            icon,
            size: None,
            tone: None,
        }
    }

    #[must_use]
    pub const fn size(mut self, size: f32) -> Self {
        self.size = Some(size);
        self
    }

    #[must_use]
    pub const fn tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }
}

/// Builder for an interactive popover list row.
pub struct ListRow<E> {
    pub(crate) label: String,
    pub(crate) icon: Option<Icon>,
    pub(crate) icon_tone: Option<Tone>,
    pub(crate) meta: Option<String>,
    pub(crate) selected: bool,
    pub(crate) disabled: bool,
    pub(crate) on_press: Option<E>,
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
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    #[must_use]
    pub fn icon_tone(mut self, tone: Tone) -> Self {
        self.icon_tone = Some(tone);
        self
    }

    #[must_use]
    pub fn meta(mut self, meta: impl Into<String>) -> Self {
        self.meta = Some(meta.into());
        self
    }

    #[must_use]
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub fn on_press(mut self, event: E) -> Self {
        self.on_press = Some(event);
        self
    }
}

pub(crate) enum SliderBinding<E> {
    Change(Rc<dyn Fn(Percent) -> E>),
    Drag(Rc<dyn Fn(Percent, DragPhase) -> E>),
}

/// Builder for a host-owned continuous slider control.
pub struct Slider<E> {
    pub(crate) value: Percent,
    pub(crate) label: String,
    pub(crate) disabled: bool,
    pub(crate) tone: Option<Tone>,
    pub(crate) on_change: Option<SliderBinding<E>>,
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
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub fn tone(mut self, tone: Tone) -> Self {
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

/// Builder for a boolean toggle switch.
pub struct Switch<E> {
    pub(crate) checked: bool,
    pub(crate) label: String,
    pub(crate) disabled: bool,
    pub(crate) on_toggle: Option<Rc<dyn Fn(bool) -> E>>,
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
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub fn on_toggle(mut self, map: impl Fn(bool) -> E + 'static) -> Self {
        self.on_toggle = Some(Rc::new(map));
        self
    }
}

/// Builder for a square or circular icon button.
pub struct IconButton<E> {
    pub(crate) icon: Icon,
    pub(crate) label: String,
    pub(crate) active: bool,
    pub(crate) tone: Option<Tone>,
    pub(crate) size: Option<f32>,
    pub(crate) icon_size: Option<f32>,
    pub(crate) round: bool,
    pub(crate) on_press: Option<E>,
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
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    #[must_use]
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }

    #[must_use]
    pub fn size(mut self, size: f32) -> Self {
        self.size = Some(size);
        self
    }

    #[must_use]
    pub fn icon_size(mut self, icon_size: f32) -> Self {
        self.icon_size = Some(icon_size);
        self
    }

    #[must_use]
    pub fn round(mut self, round: bool) -> Self {
        self.round = round;
        self
    }

    #[must_use]
    pub fn on_press(mut self, event: E) -> Self {
        self.on_press = Some(event);
        self
    }
}

/// Builder for horizontal or vertical flex stack layout.
pub struct Stack {
    pub(crate) gap: f32,
    pub(crate) align: Option<Align>,
    pub(crate) justify: Option<Justify>,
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

/// Builder for a mutually exclusive segmented control.
pub struct Segmented<E> {
    pub(crate) options: Vec<String>,
    pub(crate) selected: u32,
    pub(crate) disabled: bool,
    pub(crate) on_select: Option<Rc<dyn Fn(u32) -> E>>,
}

impl<E> Segmented<E> {
    #[must_use]
    pub fn new(options: impl IntoIterator<Item = impl Into<String>>, selected: u32) -> Self {
        Self {
            options: options.into_iter().map(Into::into).collect(),
            selected,
            disabled: false,
            on_select: None,
        }
    }

    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub fn on_select(mut self, map: impl Fn(u32) -> E + 'static) -> Self {
        self.on_select = Some(Rc::new(map));
        self
    }
}
