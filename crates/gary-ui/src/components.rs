//! Core Tinted Glass Rune element builders.

use rune::{
    Align, Color, Cursor, Curve, Easing, El, Shadow, SystemMaterial, TextStyle, col, el, row, text,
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

/// Builds a Tinted Glass popover surface with a theme-tinted vertical gradient (`0.72..0.78` dark,
/// `0.82..0.88` light), `1px` `tokens.border` rim, top specular highlight, and outer elevation
/// shadow with no inner bleed.
#[must_use]
pub fn glass_surface(
    tokens: &ThemeTokens,
    width: f32,
    radius: f32,
    px: f32,
    py: f32,
    gap: f32,
    children: impl IntoIterator<Item = El>,
) -> El {
    glass_surface_with_kind(
        tokens,
        GlassKind::Popover,
        width,
        radius,
        px,
        py,
        gap,
        children,
    )
}

/// Builds a Tinted Glass surface with an explicit [`GlassKind`] (`Popover` or `Glass`).
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "mirrors glass_surface geometry parameters with an explicit GlassKind"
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

/// Horizontal inset container used to keep headers, section labels, hairlines, and row content
/// aligned on a single `x=16` vertical axis.
#[must_use]
pub fn inset(px: f32, gap: f32, children: impl IntoIterator<Item = El>) -> El {
    col().w_full().px(px).gap(gap).children(children)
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

/// Properties for [`list_row`] and [`list_row_with_interactive`].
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

/// Taut `30pt` interactive list row (`px=8`, `radius=7`, optional `18x18` icon slot, `12.5pt` label,
/// optional metadata or trailing element, monochrome `fg` when selected).
#[must_use]
pub fn list_row(tokens: &ThemeTokens, props: ListRowProps<'_>) -> El {
    let interactive = !props.disabled;
    list_row_with_interactive(tokens, props, interactive)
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

/// Keycap pill (`5pt` radius, `1px` `tokens.border_subtle`).
#[must_use]
pub fn kbd(tokens: &ThemeTokens, label: &str) -> El {
    el().px(5.0)
        .py(1.5)
        .min_w(18.0)
        .radius(5.0)
        .fill(tokens.hover)
        .border(1.0, tokens.border_subtle)
        .center()
        .child(
            text(label)
                .font(TextStyle::new(10.0, 500.0))
                .color(tokens.fg_secondary)
                .nowrap(),
        )
}

/// One keyboard shortcut hint rendered inside [`action_footer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionHint<'a> {
    /// Keycap label (for example `"↩"` or `"esc"`).
    pub key: &'a str,
    /// Action description shown beside the keycap.
    pub label: &'a str,
}

impl<'a> ActionHint<'a> {
    /// Creates a new action hint pair.
    #[must_use]
    pub const fn new(key: &'a str, label: &'a str) -> Self {
        Self { key, label }
    }
}

/// Top hairline plus `32pt` footer row of [`kbd`] pills and `11pt` muted hint labels.
#[must_use]
pub fn action_footer(tokens: &ThemeTokens, hints: &[ActionHint<'_>]) -> El {
    let items = hints.iter().map(|hint| {
        row()
            .gap(5.0)
            .items_center()
            .child(kbd(tokens, hint.key))
            .child(
                text(hint.label)
                    .font(TextStyle::new(11.0, 400.0))
                    .color(tokens.fg_muted)
                    .nowrap(),
            )
    });

    col().w_full().child(hairline(tokens)).child(
        row()
            .w_full()
            .h(32.0)
            .px(16.0)
            .gap(14.0)
            .items_center()
            .children(items),
    )
}

/// Centered empty-state message.
#[must_use]
pub fn empty_state(tokens: &ThemeTokens, message: &str) -> El {
    col().w_full().py(16.0).gap(8.0).items_center().child(
        text(message)
            .w_full()
            .font(TextStyle::new(12.0, 400.0))
            .color(tokens.fg_secondary)
            .align(Align::Center)
            .wrap(),
    )
}
