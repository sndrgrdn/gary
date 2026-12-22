//! Animated cover-flow Rune view matching the reference Swift `Picker.swift` deck and caption pill.

use std::collections::BTreeMap;
use std::sync::Arc;

use gary_ui::ThemeTokens;
use rune::{
    Color, Curve, Easing, El, Pixels, Shadow, Spring, SurfaceFit, TextStyle, Transition, TxHandler,
    col, el, row, text,
};

use crate::catalog::NamedPalette;
use crate::layout::{
    CAPTION_GAP, CAPTION_HEIGHT, CarouselLayout, slot_corner_radius, slot_frame, slot_opacity,
    visible_slots,
};
use crate::state::{ThemePickerState, filter_catalog};

/// Stable Rune key for the floating `40pt` caption pill.
pub const CAPTION_PILL_KEY: &str = "theme.caption.pill";

/// Stable keys for the 6 caption swatch dots (`red, yellow, green, cyan, blue, magenta`).
pub const CAPTION_DOT_KEYS: [&str; 6] = [
    "theme.caption.dot.0",
    "theme.caption.dot.1",
    "theme.caption.dot.2",
    "theme.caption.dot.3",
    "theme.caption.dot.4",
    "theme.caption.dot.5",
];

const DOT_PALETTE_KEYS: [&str; 6] = ["red", "yellow", "green", "cyan", "blue", "magenta"];
const FALLBACK_STRIPE_KEYS: [&str; 8] = [
    "background",
    "red",
    "yellow",
    "green",
    "cyan",
    "blue",
    "magenta",
    "foreground",
];

/// Callback fired when a user clicks a visible theme card.
pub type CardClickFn = Arc<dyn Fn(String) + Send + Sync>;

/// Callback fired when pointer hover enters or leaves a visible theme card.
pub type CardHoverFn = Arc<dyn Fn(String, bool) + Send + Sync>;

/// Callback fired when clicking the backdrop outside cards to dismiss and revert.
pub type DismissFn = Arc<dyn Fn() + Send + Sync>;

/// Returns the stable Rune key for a theme card (`"theme.card.<id>"`).
#[must_use]
pub fn card_key(id: &str) -> String {
    format!("theme.card.{id}")
}

fn palette_color(palette: &NamedPalette, key: &str, fallback: Color) -> Color {
    let Some(raw) = palette.hex(key) else {
        return fallback;
    };
    let Some([r, g, b]) = crate::catalog::parse_hex_rgb(raw) else {
        return fallback;
    };
    Color::srgba_u8(r, g, b, 255)
}

fn card_artwork(palette: &NamedPalette, preview: Option<&Pixels>, layout: &CarouselLayout) -> El {
    if let Some(pixels) = preview {
        el().size(layout.expanded_width, layout.expanded_height)
            .shrink_by(0.0)
            .role("image")
            .pixels_fit(pixels, SurfaceFit::Fill)
    } else {
        let stripe_w = layout.expanded_width / (FALLBACK_STRIPE_KEYS.len() as f32);
        let mut r = row()
            .key(format!("theme.card.fallback.{}", palette.id))
            .size(layout.expanded_width, layout.expanded_height)
            .shrink_by(0.0)
            .gap(0.0);
        for key in FALLBACK_STRIPE_KEYS {
            let color = palette_color(palette, key, Color::srgba_u8(90, 96, 110, 255));
            r = r.child(
                el().size(stripe_w, layout.expanded_height)
                    .shrink_by(0.0)
                    .fill(color),
            );
        }
        r
    }
}

struct CardProps<'a> {
    palette: &'a NamedPalette,
    relative: i32,
    layout: &'a CarouselLayout,
    current_bg: Color,
    preview: Option<&'a Pixels>,
    hovered: bool,
    pressed: bool,
    on_click: Option<&'a CardClickFn>,
    on_hover: Option<&'a CardHoverFn>,
}

fn build_card(props: CardProps<'_>) -> El {
    let CardProps {
        palette,
        relative,
        layout,
        current_bg,
        preview,
        hovered,
        pressed,
        on_click,
        on_hover,
    } = props;
    let selected = relative == 0;
    let frame = slot_frame(relative, layout);
    let corner = slot_corner_radius(frame);
    let dim_alpha = if selected {
        0.0
    } else if hovered {
        0.20
    } else {
        0.42
    };
    let border_color = if selected {
        palette_color(palette, "accent", Color::srgba_u8(122, 162, 247, 255))
    } else {
        Color::WHITE.alpha(0.12)
    };
    let border_w = if selected { 2.5 } else { 1.0 };
    let art = card_artwork(palette, preview, layout);
    let dim = el()
        .absolute(0.0, 0.0)
        .size(frame.width, frame.height)
        .fill(current_bg.alpha(dim_alpha))
        .motion(Spring::smooth(0.15, 0.0));
    let mut inner = el()
        .size(frame.width, frame.height)
        .radius(corner)
        .clip_rounded(corner)
        .center()
        .border(border_w, border_color)
        .child(art)
        .child(dim);

    if let Some(cb) = on_click {
        let cb = Arc::clone(cb);
        let id = palette.id.clone();
        inner = inner.on_press(TxHandler::any(move |_| cb(id.clone())));
    }
    if let Some(cb) = on_hover {
        let cb = Arc::clone(cb);
        let id = palette.id.clone();
        inner = inner.on_hover_change_any(move |inside, tx| {
            cb(id.clone(), inside);
            tx.instant();
        });
    }

    let opacity = slot_opacity(relative, layout.radius);
    let scale = if pressed { 0.97 } else { 1.0 };
    let press_curve = Curve::tween(if pressed { 0.12 } else { 0.16 }, Easing::EASE_OUT);

    let mut slot = el()
        .key(card_key(&palette.id))
        .absolute(frame.x, frame.y)
        .size(frame.width, frame.height)
        .radius(corner)
        .layer_opacity(opacity)
        .scale(scale)
        .scale_motion(press_curve)
        .transition(Transition::none())
        .motion(Spring::smooth(0.35, 0.0))
        .child(inner);
    if selected {
        slot = slot.shadow_outside().box_shadow(Shadow {
            x: 0.0,
            y: 16.0,
            blur: 28.0,
            spread: 0.0,
            color: Color::srgba_u8(0, 0, 0, 115),
            inset: false,
        });
    }
    slot
}

fn build_caption_pill(selected: Option<&NamedPalette>, query: &str, tokens: &ThemeTokens) -> El {
    let fg = if tokens.is_dark {
        Color::WHITE
    } else {
        tokens.fg
    };
    let mut content = row().h_full().items_center().gap(12.0);
    if let Some(theme) = selected {
        content = content.child(
            text(&theme.name)
                .key("theme.caption.name")
                .font(TextStyle::new(17.0, 600.0))
                .color(fg)
                .nowrap(),
        );
        let mut dots = row().items_center().gap(5.0);
        for (idx, key) in DOT_PALETTE_KEYS.iter().enumerate() {
            let dot_color = palette_color(theme, key, Color::srgba_u8(128, 128, 128, 255));
            dots = dots.child(
                el().key(CAPTION_DOT_KEYS[idx])
                    .size(9.0, 9.0)
                    .shrink_by(0.0)
                    .radius(4.5)
                    .fill(dot_color)
                    .border(0.5, Color::WHITE.alpha(0.20)),
            );
        }
        content = content.child(dots);
    } else {
        content = content.child(
            text("No matches")
                .key("theme.caption.empty")
                .font(TextStyle::new(17.0, 600.0))
                .color(fg.alpha(0.60))
                .nowrap(),
        );
    }
    if !query.is_empty() {
        content = content
            .child(el().size(1.0, 16.0).shrink_by(0.0).fill(fg.alpha(0.20)))
            .child(
                row()
                    .items_center()
                    .gap(5.0)
                    .child(
                        text("⌕")
                            .font(TextStyle::new(14.0, 400.0))
                            .color(fg.alpha(0.75))
                            .nowrap(),
                    )
                    .child(
                        text(query)
                            .key("theme.caption.query")
                            .font(TextStyle::new(14.0, 400.0))
                            .color(fg.alpha(0.75))
                            .nowrap(),
                    ),
            );
    }

    let glass_bg = if tokens.is_dark {
        Color::srgba_u8(28, 30, 38, 232)
    } else {
        Color::srgba_u8(246, 246, 250, 236)
    };
    let border = if tokens.is_dark {
        Color::WHITE.alpha(0.14)
    } else {
        Color::BLACK.alpha(0.14)
    };
    el().key(CAPTION_PILL_KEY)
        .h(CAPTION_HEIGHT)
        .radius(CAPTION_HEIGHT * 0.5)
        .transition(Transition::none())
        .shadow_outside()
        .box_shadow(Shadow {
            x: 0.0,
            y: 6.0,
            blur: 12.0,
            spread: 0.0,
            color: Color::srgba_u8(0, 0, 0, 64),
            inset: false,
        })
        .child(
            el().h(CAPTION_HEIGHT)
                .px(18.0)
                .radius(CAPTION_HEIGHT * 0.5)
                .fill(glass_bg)
                .border(1.0, border)
                .center()
                .child(content),
        )
}

/// Renders the cover-flow theme switcher without click handlers (for pure layout/GPU verification).
#[must_use]
pub fn render_theme_picker(
    state: &ThemePickerState,
    catalog: &[NamedPalette],
    tokens: &ThemeTokens,
    layout: &CarouselLayout,
    previews: &BTreeMap<String, Pixels>,
    backdrop: Option<(&str, &Pixels)>,
) -> El {
    render_theme_picker_interactive(
        state, catalog, tokens, layout, previews, backdrop, None, None, None,
    )
}

/// Renders the cover-flow theme switcher with optional card-click, hover, and backdrop-dismiss callbacks.
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "explicit inputs for theme state, assets, and optional overlay callbacks"
)]
pub fn render_theme_picker_interactive(
    state: &ThemePickerState,
    catalog: &[NamedPalette],
    tokens: &ThemeTokens,
    layout: &CarouselLayout,
    previews: &BTreeMap<String, Pixels>,
    backdrop: Option<(&str, &Pixels)>,
    on_click: Option<&CardClickFn>,
    on_hover: Option<&CardHoverFn>,
    on_dismiss: Option<&DismissFn>,
) -> El {
    render_theme_picker_with_filtered(
        state, catalog, None, tokens, layout, previews, backdrop, on_click, on_hover, on_dismiss,
    )
}

/// Renders the cover-flow theme switcher reusing a precomputed `filter_catalog` slice when given.
#[expect(
    clippy::too_many_arguments,
    reason = "explicit inputs for theme state, pre-filtered slice, assets, and callbacks"
)]
pub(crate) fn render_theme_picker_with_filtered<'a>(
    state: &ThemePickerState,
    catalog: &'a [NamedPalette],
    prefiltered: Option<&[(usize, &'a NamedPalette)]>,
    tokens: &ThemeTokens,
    layout: &CarouselLayout,
    previews: &BTreeMap<String, Pixels>,
    backdrop: Option<(&str, &Pixels)>,
    on_click: Option<&CardClickFn>,
    on_hover: Option<&CardHoverFn>,
    on_dismiss: Option<&DismissFn>,
) -> El {
    let (active_id, query, selected, hovered_id, pressed_id) = match state {
        ThemePickerState::Hidden { .. } => {
            return el()
                .key("theme.root")
                .size(layout.display_width, layout.display_height);
        }
        ThemePickerState::Open {
            active_id,
            query,
            selected,
            hovered_id,
            pressed_id,
            ..
        } => (
            active_id.as_str(),
            query.as_str(),
            *selected,
            hovered_id.as_deref(),
            pressed_id.as_deref(),
        ),
        ThemePickerState::Closing {
            active_id,
            query,
            selected,
            ..
        } => (active_id.as_str(), query.as_str(), *selected, None, None),
    };

    let current_bg = catalog
        .iter()
        .find(|p| p.id == active_id)
        .map_or(tokens.bg, |p| palette_color(p, "background", tokens.bg));
    let owned_filtered;
    let filtered = match prefiltered {
        Some(slice) => slice,
        None => {
            owned_filtered = filter_catalog(catalog, query);
            owned_filtered.as_slice()
        }
    };
    let slots = visible_slots(filtered.len(), selected, layout.radius);
    let selected_palette = filtered.get(selected).map(|(_, p)| *p);
    let selected_bg =
        selected_palette.map_or(tokens.bg, |p| palette_color(p, "background", tokens.bg));
    let scrim_color = if tokens.is_dark {
        Color::BLACK.alpha(0.22)
    } else {
        Color::BLACK.alpha(0.12)
    };

    let mut deck = el()
        .key("theme.deck")
        .size(layout.container_width, layout.expanded_height)
        .transition(Transition::none());
    for slot in slots {
        if let Some((_, palette)) = filtered.get(slot.match_index) {
            let preview = previews.get(&palette.id);
            let hovered = hovered_id == Some(palette.id.as_str());
            let pressed = pressed_id == Some(palette.id.as_str());
            deck = deck.child(build_card(CardProps {
                palette,
                relative: slot.relative,
                layout,
                current_bg,
                preview,
                hovered,
                pressed,
                on_click,
                on_hover,
            }));
        }
    }

    let caption = build_caption_pill(selected_palette, query, tokens);
    let mut scrim = el()
        .key("theme.backdrop.scrim")
        .absolute(0.0, 0.0)
        .size(layout.display_width, layout.display_height)
        .fill(scrim_color)
        .transition(Transition::none());
    if let Some(cb) = on_dismiss {
        let cb = Arc::clone(cb);
        scrim = scrim.on_press(TxHandler::any(move |_| cb()));
    }

    let mut root = el()
        .key("theme.root")
        .size(layout.display_width, layout.display_height)
        .child(
            el().key("theme.backdrop.base")
                .absolute(0.0, 0.0)
                .size(layout.display_width, layout.display_height)
                .fill(selected_bg)
                .transition(Transition::none()),
        );
    if let Some((bd_id, bd_px)) = backdrop {
        root = root.child(
            el().key(format!("theme.backdrop.{bd_id}"))
                .absolute(0.0, 0.0)
                .size(layout.display_width, layout.display_height)
                .role("image")
                .pixels_fit(bd_px, SurfaceFit::Fill)
                .transition(Transition::none())
                .motion(Spring::smooth(0.35, 0.0)),
        );
    }
    root.child(scrim).child(
        col()
            .key("theme.deck.wrap")
            .absolute(layout.origin_x, layout.origin_y)
            .w(layout.container_width)
            .items_center()
            .gap(CAPTION_GAP)
            .transition(Transition::none())
            .mount_whole()
            .child(deck)
            .child(caption),
    )
}
