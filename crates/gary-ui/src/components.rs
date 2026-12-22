//! Core Tinted Glass Rune element builders.

use std::sync::OnceLock;

use rune::{
    Align, Color, Cursor, Curve, Easing, El, Pixels, Shadow, Side, SurfaceFit, SvgRasterOptions,
    SystemMaterial, TextStyle, TxHandler, col, el, row, svg_rgba_with_options, text,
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
    let inner = el()
        .system_material(kind.into_material())
        .w(width)
        .radius(r)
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
        );
    el().w(width)
        .radius(r)
        .shadow_outside()
        .box_shadow(Shadow {
            x: 0.0,
            y: 1.5,
            blur: 6.0,
            spread: 0.0,
            color: Color::srgba_u8(0, 0, 0, elevation_alpha),
            inset: false,
        })
        .child(inner)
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
        .shrink_by(0.0)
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
    /// Keycap label (for example `"↩"` or `"Esc"`).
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

const CHEVRON_DOWN_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>"##;
const CHECK_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#ffffff" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>"##;
const MENU_ICON_SIZE: f32 = 12.0;
const MENU_ICON_RASTER_PX: u32 = 24;

fn cached_svg(slot: &'static OnceLock<Option<Pixels>>, svg: &str) -> Option<&'static Pixels> {
    slot.get_or_init(|| {
        let opts = SvgRasterOptions::new(MENU_ICON_RASTER_PX);
        svg_rgba_with_options(svg.as_bytes(), &opts)
            .ok()
            .map(|(w, h, rgba)| Pixels::from_rgba(w, h, rgba))
    })
    .as_ref()
}

fn tinted_small_icon(
    slot: &'static OnceLock<Option<Pixels>>,
    svg: &str,
    fallback: &str,
    color: Color,
) -> El {
    if let Some(pixels) = cached_svg(slot, svg) {
        el().size(MENU_ICON_SIZE, MENU_ICON_SIZE)
            .shrink_by(0.0)
            .role("image")
            .pixels_fit(pixels, SurfaceFit::Fit)
            .pixels_tint(color)
    } else {
        text(fallback)
            .font(TextStyle::new(11.0, 600.0))
            .color(color)
            .nowrap()
    }
}

/// Option descriptor rendered inside [`dropdown_menu`].
#[derive(Debug, Clone, Copy)]
pub struct DropdownOption<'a> {
    /// Stable Rune element key for this menu item.
    pub key: &'a str,
    /// Single-line option label.
    pub label: &'a str,
    /// Whether this option is currently active and displays a trailing checkmark.
    pub selected: bool,
}

/// Compact Tinted Glass dropdown trigger pill with a trailing disclosure chevron.
#[must_use]
pub fn dropdown_trigger(
    tokens: &ThemeTokens,
    key: &str,
    label: &str,
    active: bool,
    open: bool,
    max_label_w: Option<f32>,
    on_press: Option<TxHandler>,
) -> El {
    static CHEVRON_ICON: OnceLock<Option<Pixels>> = OnceLock::new();
    let highlighted = open || active;
    let mut lbl = text(label)
        .font(TextStyle::new(11.0, 500.0).features("'tnum' 1"))
        .color(if highlighted {
            tokens.fg
        } else {
            tokens.fg_secondary
        })
        .nowrap()
        .truncate();
    if let Some(max_w) = max_label_w {
        lbl = lbl.max_w(max_w);
    }

    let mut trigger = row()
        .key(key)
        .px(8.0)
        .h(24.0)
        .gap(5.0)
        .radius(6.0)
        .shrink_by(0.0)
        .items_center()
        .fill(if highlighted {
            tokens.accent.alpha(if open { 0.28 } else { 0.20 })
        } else {
            tokens.hover
        })
        .border(
            1.0,
            if highlighted {
                tokens.accent.alpha(if open { 0.65 } else { 0.50 })
            } else {
                tokens.border_subtle
            },
        )
        .child(lbl)
        .child(tinted_small_icon(
            &CHEVRON_ICON,
            CHEVRON_DOWN_SVG,
            "▾",
            if highlighted {
                tokens.fg
            } else {
                tokens.fg_muted
            },
        ));
    if let Some(handler) = on_press {
        trigger = trigger
            .hover(if highlighted {
                tokens.accent.alpha(0.30)
            } else {
                tokens.press
            })
            .cursor(Cursor::Pointer)
            .on_press(handler);
    }
    trigger
}

/// Floating Tinted Glass menu anchored to `anchor_key` via [`El::anchored_fit`].
///
/// Uses an opaque-enough glass wash without nesting a second `SystemMaterial` layer.
#[must_use]
pub fn dropdown_menu(
    tokens: &ThemeTokens,
    menu_key: &str,
    anchor_key: &str,
    side: Side,
    align: Align,
    min_width: f32,
    options: Vec<(DropdownOption<'_>, Option<TxHandler>)>,
) -> El {
    static CHECK_ICON: OnceLock<Option<Pixels>> = OnceLock::new();
    let (top, bottom) = tokens.glass_gradient();
    let elevation_alpha = if tokens.is_dark { 120 } else { 52 };
    let mut items = Vec::with_capacity(options.len());
    for (opt, on_press) in options {
        let mut r = row()
            .key(opt.key)
            .w_full()
            .h(28.0)
            .px(8.0)
            .gap(10.0)
            .radius(6.0)
            .items_center()
            .fill(if opt.selected {
                tokens.selected
            } else {
                Color::TRANSPARENT
            })
            .child(
                text(opt.label)
                    .grow(1.0)
                    .min_w(0.0)
                    .font(TextStyle::new(
                        12.0,
                        if opt.selected { 500.0 } else { 400.0 },
                    ))
                    .color(tokens.fg)
                    .nowrap()
                    .truncate(),
            );
        if opt.selected {
            r = r.child(tinted_small_icon(
                &CHECK_ICON,
                CHECK_SVG,
                "✓",
                tokens.accent,
            ));
        } else {
            r = r.child(el().size(MENU_ICON_SIZE, MENU_ICON_SIZE).shrink_by(0.0));
        }
        if let Some(handler) = on_press {
            r = r
                .hover(if opt.selected {
                    tokens.selected_hover
                } else {
                    tokens.hover
                })
                .cursor(Cursor::Pointer)
                .on_press(handler);
        }
        items.push(r);
    }

    col()
        .key(menu_key)
        .min_w(min_width)
        .px(4.0)
        .py(4.0)
        .gap(2.0)
        .radius(10.0)
        .linear_gradient(
            180_f32.to_radians(),
            [(0.0, top.alpha(0.96)), (1.0, bottom.alpha(0.98))],
        )
        .border(1.0, tokens.border)
        .box_shadow(Shadow {
            x: 0.0,
            y: 4.0,
            blur: 14.0,
            spread: 0.0,
            color: Color::srgba_u8(0, 0, 0, elevation_alpha),
            inset: false,
        })
        .children(items)
        .anchored_fit(anchor_key, side, align, 4.0)
}
