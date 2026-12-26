//! Core Carbon Glass Rune element builders and Quartz micro-motion curves.

use rune::{
    Anim, Color, Cursor, Curve, Easing, El, Shadow, SystemMaterial, TextStyle, col, el, row, text,
};

use crate::tokens::ThemeTokens;

/// Emil's strong ease-out cubic Bezier curve (`cubic-bezier(0.23, 1, 0.32, 1)`).
pub const EASE_OUT_STRONG: Easing = Easing::cubic(0.23, 1.0, 0.32, 1.0);

/// Crisp `75ms` hover-exit curve paired with `Anim::INSTANT` hover-enter.
#[must_use]
pub fn hover_exit_anim() -> Anim {
    Curve::tween_proportional(0.075, EASE_OUT_STRONG)
}

/// Tactile `80ms` press-down curve for `.press_scale(0.97)`.
#[must_use]
pub fn press_down_anim() -> Anim {
    Curve::tween_proportional(0.08, EASE_OUT_STRONG)
}

/// Tactile `140ms` press-release curve for `.press_scale(0.97)`.
#[must_use]
pub fn press_up_anim() -> Anim {
    Curve::tween_proportional(0.14, EASE_OUT_STRONG)
}

/// Smooth `150ms` glide for switch thumbs and sliding segmented-control pills.
#[must_use]
pub fn control_slide_anim() -> Anim {
    Curve::tween_proportional(0.15, EASE_OUT_STRONG)
}

/// Layout geometry for a Carbon Glass surface built by [`glass_surface`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassSurfaceProps {
    pub width: f32,
    pub radius: f32,
    pub px: f32,
    pub py: f32,
    pub gap: f32,
}

/// Builds a Carbon Glass surface using `SystemMaterial::Popover`.
#[must_use]
pub fn glass_surface(
    tokens: &ThemeTokens,
    props: GlassSurfaceProps,
    children: impl IntoIterator<Item = El>,
) -> El {
    let (top, bottom) = tokens.glass_gradient();
    let r = props.radius.max(0.0);
    let elevation_alpha = if tokens.is_dark { 92 } else { 34 };
    let specular_alpha = if tokens.is_dark { 18 } else { 150 };
    let inner = el()
        .system_material(SystemMaterial::Popover)
        .w(props.width)
        .radius(r)
        .clip_rounded(r)
        .child(
            col()
                .w(props.width)
                .px(props.px)
                .py(props.py)
                .gap(props.gap)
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
        );
    el().w(props.width)
        .radius(r)
        .shadow_outside()
        .box_shadow(Shadow {
            x: 0.0,
            y: 2.5,
            blur: 8.0,
            spread: 0.0,
            color: Color::srgba_u8(0, 0, 0, elevation_alpha),
            inset: false,
        })
        .child(inner)
}

/// Panel header row with a `13pt` semibold title and an optional trailing element.
#[must_use]
pub fn panel_header(tokens: &ThemeTokens, title: &str, right: Option<El>) -> El {
    let mut header = row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(8.0)
        .child(
            text(title)
                .font(TextStyle::new(13.0, 600.0))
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
        .w_full()
        .nowrap()
        .truncate()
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

/// Taut `28pt` list row with explicit interactivity control.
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
        .h(28.0)
        .px(7.0)
        .gap(8.0)
        .radius(6.0)
        .items_center()
        .label(props.label);

    if let Some(key) = props.key {
        r = r.key(key);
    }
    if props.selected {
        r = r
            .fill(tokens.selected)
            .border(1.0, tokens.border_subtle)
            .focus_selected(true);
    }
    if props.disabled {
        r = r.disabled(true);
    } else if interactive {
        let hover_fill = if props.selected {
            tokens.selected_hover
        } else {
            tokens.hover
        };
        r = r
            .hover(hover_fill)
            .press(tokens.press)
            .hover_motion(Anim::INSTANT, hover_exit_anim())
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
