//! Core Tinted Glass Rune element builders.

use rune::{
    Color, Cursor, Curve, Easing, El, Shadow, SystemMaterial, TextStyle, col, el, row, text,
};

use crate::tokens::ThemeTokens;

/// Frosted backdrop material preset for [`glass_surface_with_kind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlassKind {
    /// Floating popover or menu backdrop (`SystemMaterial::Popover`).
    Popover,
    /// Command overlay or panel backdrop (`SystemMaterial::Glass`).
    Glass,
}

impl GlassKind {
    const fn into_material(self) -> SystemMaterial {
        match self {
            Self::Popover => SystemMaterial::Popover,
            Self::Glass => SystemMaterial::Glass,
        }
    }
}

/// Builds a Tinted Glass surface with an explicit [`GlassKind`] (`Popover` or `Glass`).
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "explicit geometry and material parameters for Tinted Glass surfaces"
)]
pub fn glass_surface_with_kind(
    tokens: &ThemeTokens,
    kind: GlassKind,
    width: f32,
    radius: f32,
    px: f32,
    py: f32,
    gap: f32,
    children: impl IntoIterator<Item = El>,
) -> El {
    let (top, bottom) = tokens.glass_gradient();
    let r = radius.max(0.0);
    let elevation_alpha = if tokens.is_dark { 71 } else { 36 };
    let specular_alpha = if tokens.is_dark { 31 } else { 140 };
    el().system_material(kind.into_material())
        .w(width)
        .radius(r)
        .shadow_outside()
        .box_shadow(Shadow {
            x: 0.0,
            y: 4.0,
            blur: 12.0,
            spread: 0.0,
            color: Color::srgba_u8(0, 0, 0, elevation_alpha),
            inset: false,
        })
        .clip_rounded(r)
        .child(
            col()
                .w(width)
                .px(px)
                .py(py)
                .gap(gap)
                .radius(r)
                .linear_gradient(180_f32.to_radians(), [(0.0, top), (1.0, bottom)])
                .border(1.0, tokens.border)
                .box_shadow(Shadow {
                    x: 0.0,
                    y: 1.0,
                    blur: 0.0,
                    spread: 0.0,
                    color: Color::srgba_u8(255, 255, 255, specular_alpha),
                    inset: true,
                })
                .children(children),
        )
}

/// Panel header row with a `13.5pt` semibold title and an optional trailing element.
#[must_use]
pub fn panel_header(tokens: &ThemeTokens, title: &str, right: Option<El>) -> El {
    let mut header = row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(8.0)
        .child(
            text(title)
                .font(TextStyle::new(13.5, 600.0))
                .color(tokens.fg)
                .nowrap()
                .truncate(),
        );
    if let Some(trailing) = right {
        header = header.child(trailing);
    }
    header
}

/// Quiet sentence-case `11pt` medium section label in `tokens.fg_muted`.
#[must_use]
pub fn section_label(tokens: &ThemeTokens, label: &str) -> El {
    text(label)
        .font(TextStyle::new(11.0, 500.0))
        .color(tokens.fg_muted)
        .nowrap()
}

/// Full-width `1px` hairline divider in `tokens.border_subtle`.
#[must_use]
pub fn hairline(tokens: &ThemeTokens) -> El {
    el().w_full().h(1.0).fill(tokens.border_subtle)
}

/// Properties for [`list_row_with_interactive`].
#[derive(Default)]
pub struct ListRowProps<'a> {
    /// Primary row label text.
    pub label: &'a str,
    /// Optional leading icon rendered inside an `18x18` centered slot.
    pub icon: Option<El>,
    /// Optional muted tabular metadata text shown on the right when `trailing` is absent.
    pub meta: Option<&'a str>,
    /// Optional custom trailing element (takes precedence over `meta`).
    pub trailing: Option<El>,
    /// Whether the row is selected.
    pub selected: bool,
    /// Whether the row is disabled.
    pub disabled: bool,
    /// Optional stable Rune key.
    pub key: Option<&'a str>,
}

/// Taut `30pt` list row with explicit interactivity control.
///
/// When `interactive` is `false` (or `props.disabled` is `true`), hover/press overlays, hover
/// motion, and the pointer cursor are omitted so non-clickable rows do not present fake click
/// affordances.
#[must_use]
pub fn list_row_with_interactive(
    tokens: &ThemeTokens,
    props: ListRowProps<'_>,
    interactive: bool,
) -> El {
    let mut r = row()
        .w_full()
        .h(30.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .label(props.label);

    if let Some(key) = props.key {
        r = r.key(key);
    }
    if props.selected {
        r = r.fill(tokens.selected).focus_selected(true);
    }
    if props.disabled {
        r = r.disabled(true);
    } else if interactive {
        let hover_anim = Curve::tween_proportional(0.1, Easing::EASE_OUT);
        let hover_fill = if props.selected {
            tokens.selected_hover
        } else {
            tokens.hover
        };
        r = r
            .hover(hover_fill)
            .press(tokens.press)
            .hover_motion(hover_anim, hover_anim)
            .cursor(Cursor::Pointer);
    }

    if let Some(icon) = props.icon {
        r = r.child(el().size(18.0, 18.0).shrink_by(0.0).center().child(icon));
    }

    let label_weight = if props.selected { 500.0 } else { 400.0 };
    let label_color = if props.disabled {
        tokens.fg_faint
    } else {
        tokens.fg
    };
    r = r.child(
        text(props.label)
            .grow(1.0)
            .font(TextStyle::new(12.5, label_weight))
            .color(label_color)
            .nowrap()
            .truncate(),
    );

    if let Some(trailing) = props.trailing {
        r = r.child(trailing);
    } else if let Some(meta) = props.meta {
        r = r.child(
            text(meta)
                .font(TextStyle::new(11.0, 400.0).features("'tnum' 1"))
                .color(tokens.fg_muted)
                .nowrap()
                .truncate()
                .shrink_by(0.0)
                .max_w(120.0),
        );
    }

    r
}
