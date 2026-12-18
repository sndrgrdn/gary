//! Pure geometry, display topology, bar sections, and surface placement types.

use serde::{Deserialize, Serialize};

use crate::id::DisplayId;

/// 2D point in logical screen points.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    #[must_use]
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

/// 2D size in logical screen points.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

impl Size {
    pub const ZERO: Self = Self {
        width: 0.0,
        height: 0.0,
    };

    #[must_use]
    pub const fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }
}

/// Axis-aligned rectangle in logical points.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub origin: Point,
    pub size: Size,
}

impl Rect {
    pub const ZERO: Self = Self {
        origin: Point::ZERO,
        size: Size::ZERO,
    };

    #[must_use]
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            origin: Point::new(x, y),
            size: Size::new(width, height),
        }
    }

    /// Returns true when origin and size are finite and width/height are non-negative.
    #[must_use]
    pub fn is_valid(self) -> bool {
        self.origin.x.is_finite()
            && self.origin.y.is_finite()
            && self.size.width.is_finite()
            && self.size.height.is_finite()
            && self.size.width >= 0.0
            && self.size.height >= 0.0
    }

    #[must_use]
    pub fn min_x(self) -> f64 {
        self.origin.x
    }

    #[must_use]
    pub fn max_x(self) -> f64 {
        self.origin.x + self.size.width
    }

    #[must_use]
    pub fn min_y(self) -> f64 {
        self.origin.y
    }

    #[must_use]
    pub fn max_y(self) -> f64 {
        self.origin.y + self.size.height
    }

    #[must_use]
    pub fn contains(self, p: Point) -> bool {
        self.is_valid()
            && p.x.is_finite()
            && p.y.is_finite()
            && p.x >= self.min_x()
            && p.x <= self.max_x()
            && p.y >= self.min_y()
            && p.y <= self.max_y()
    }
}

/// Four-sided edge values (anchors, insets, margins).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Edges<T> {
    pub top: T,
    pub bottom: T,
    pub left: T,
    pub right: T,
}

impl<T> Edges<T> {
    #[must_use]
    pub const fn new(top: T, bottom: T, left: T, right: T) -> Self {
        Self {
            top,
            bottom,
            left,
            right,
        }
    }
}

/// Horizontal span of a display's camera notch relative to the display's left edge.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NotchRange {
    pub left: f64,
    pub right: f64,
}

impl NotchRange {
    /// Creates a valid notch range when `0.0 <= left < right`.
    #[must_use]
    pub fn new(left: f64, right: f64) -> Option<Self> {
        if left.is_finite() && right.is_finite() && left >= 0.0 && right > left {
            Some(Self { left, right })
        } else {
            None
        }
    }

    #[must_use]
    pub fn width(self) -> f64 {
        self.right - self.left
    }
}

/// Pure snapshot of one attached display.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DisplayInfo {
    pub id: DisplayId,
    pub index: usize,
    pub frame: Rect,
    pub band: f64,
    pub notch: Option<NotchRange>,
    pub refresh_rate: u32,
}

impl DisplayInfo {
    /// Returns true when this is the primary display (`index == 0`).
    #[must_use]
    pub const fn is_main(&self) -> bool {
        self.index == 0
    }

    /// Snaps a widget origin inside this display's top menu-bar band to the full band height.
    ///
    /// Returns `origin` unchanged when coordinates are non-finite or outside this display's band.
    #[must_use]
    pub fn attachment(&self, origin: Rect) -> Rect {
        if !self.frame.is_valid()
            || !origin.is_valid()
            || !self.band.is_finite()
            || self.band <= 0.0
        {
            return origin;
        }
        let band_bottom = self.frame.max_y() - self.band;
        let in_x = origin.max_x() >= self.frame.min_x() && origin.min_x() <= self.frame.max_x();
        let in_band_y = origin.min_y() >= band_bottom && origin.min_y() <= self.frame.max_y();
        if !(in_x && in_band_y) {
            return origin;
        }
        Rect::new(origin.min_x(), band_bottom, origin.size.width, self.band)
    }
}

/// Z-ordering layer for a surface overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SurfaceLayer {
    Desktop,
    Below,
    Normal,
    Top,
    Overlay,
    Notch,
}

impl SurfaceLayer {
    /// Maps each logical layer to its macOS `NSWindow.Level` integer.
    #[must_use]
    pub const fn macos_level(self) -> isize {
        match self {
            Self::Desktop => -2147483623,
            Self::Below => -1,
            Self::Normal => 0,
            Self::Top => 24,
            Self::Overlay => 25,
            Self::Notch => 26,
        }
    }
}

/// Which display(s) a surface mounts onto.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenSelector {
    Main,
    Focused,
    All,
    Index(usize),
}

impl ScreenSelector {
    /// Selects matching displays in deterministic order.
    #[must_use]
    pub fn select<'a>(
        self,
        displays: &'a [DisplayInfo],
        focused: Option<&DisplayId>,
    ) -> Vec<&'a DisplayInfo> {
        let main = || {
            displays
                .iter()
                .find(|d| d.is_main())
                .or_else(|| displays.first())
        };
        match self {
            Self::All => displays.iter().collect(),
            Self::Main => main().into_iter().collect(),
            Self::Focused => focused
                .and_then(|id| displays.iter().find(|d| &d.id == id))
                .or_else(main)
                .into_iter()
                .collect(),
            Self::Index(idx) => displays
                .iter()
                .find(|d| d.index == idx)
                .or_else(main)
                .into_iter()
                .collect(),
        }
    }
}

/// Five ordered sections of Gary's built-in bar (split around the notch between `CenterBegin` and `Center`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum BarSection {
    #[serde(rename = "left")]
    Left,
    #[serde(rename = "centerBegin")]
    CenterBegin,
    #[serde(rename = "center")]
    Center,
    #[serde(rename = "centerEnd")]
    CenterEnd,
    #[serde(rename = "right")]
    Right,
}

impl BarSection {
    pub const ALL: [Self; 5] = [
        Self::Left,
        Self::CenterBegin,
        Self::Center,
        Self::CenterEnd,
        Self::Right,
    ];
}

/// Built-in bar background style.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum BarBackground {
    #[default]
    Solid,
    Glassy,
    None,
}

/// Surface window background material.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum SurfaceBackground {
    #[default]
    Solid,
    None,
    Backdrop,
}

/// Whether a surface participates in screen-edge exclusion zones.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ExclusionMode {
    #[default]
    Normal,
    Ignore,
}
