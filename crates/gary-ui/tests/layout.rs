//! Headless Rune layout and alignment tests for `gary-ui` Tinted Glass components.

use std::collections::BTreeMap;

use gary_config::{BarTheme, FontTheme, Palette, RadiusTheme, SpacingTheme, Theme};
use gary_types::Rgba;
use gary_ui::{
    ActionHint, GlassKind, ListRowProps, ThemeTokens, action_footer, empty_state, glass_surface,
    glass_surface_with_kind, hairline, inset, kbd, list_row, list_row_with_interactive,
    panel_header, section_label,
};
use rune::{Cursor, Cx, El, ElementInfo, Env, Runtime, el, text};

type ViewBuilder = Box<dyn Fn(&mut Cx<ViewState>) -> El>;

struct ViewState {
    build: ViewBuilder,
}

fn render_view(state: &ViewState, cx: &mut Cx<ViewState>) -> El {
    (state.build)(cx)
}

fn dark_theme() -> Theme {
    Theme::from_palette(&Palette::default())
}

fn light_theme() -> Theme {
    let mut colors = BTreeMap::new();
    for (name, rgba) in [
        ("background", Rgba::from_u8(0xf5, 0xf4, 0xf0, 255)),
        ("foreground", Rgba::from_u8(0x1c, 0x1b, 0x19, 255)),
        ("accent", Rgba::from_u8(0x2b, 0x59, 0xc3, 255)),
        ("green", Rgba::from_u8(0x2e, 0x7d, 0x32, 255)),
        ("yellow", Rgba::from_u8(0xb2, 0x6a, 0x00, 255)),
        ("red", Rgba::from_u8(0xc6, 0x28, 0x28, 255)),
    ] {
        colors.insert(name.to_owned(), rgba);
    }
    Theme {
        colors,
        font: FontTheme::default(),
        spacing: SpacingTheme::default(),
        radius: RadiusTheme::default(),
        bar: BarTheme::default(),
    }
}

fn render_headless(
    logical_size: (f32, f32),
    dark: bool,
    build: impl Fn(&mut Cx<ViewState>) -> El + 'static,
) -> (Vec<ElementInfo>, Vec<String>) {
    let mut rt = Runtime::new(
        ViewState {
            build: Box::new(build),
        },
        render_view,
        logical_size,
        Env::new(dark, 2.0),
    );
    rt.transparent = true;
    let _ = rt.step_headless(0.0);
    rt.settle_all();
    let elements = rt.elements().to_vec();
    let warnings = rt
        .overflow_warnings()
        .into_iter()
        .map(|w| w.message)
        .collect();
    (elements, warnings)
}

fn find_by_key<'a>(elements: &'a [ElementInfo], key: &str) -> Option<&'a ElementInfo> {
    elements.iter().find(|e| e.key.as_deref() == Some(key))
}

fn find_by_text<'a>(elements: &'a [ElementInfo], content: &str) -> Option<&'a ElementInfo> {
    elements.iter().find(|e| e.text.as_deref() == Some(content))
}

fn assert_near(actual: Option<f32>, expected: f32, context: &str) {
    assert!(actual.is_some(), "{context}: element missing");
    if let Some(value) = actual {
        assert!(
            (value - expected).abs() < 0.01,
            "{context}: expected {expected}, got {value}"
        );
    }
}

fn assert_overlay_panel_layout(theme: &Theme, dark: bool) {
    let tokens = ThemeTokens::from_theme(theme);
    assert_eq!(tokens.is_dark, dark);

    let (elements, warnings) = render_headless((360.0, 400.0), dark, move |_| {
        glass_surface_with_kind(
            &tokens,
            GlassKind::Glass,
            340.0,
            16.0,
            0.0,
            0.0,
            0.0,
            [
                inset(
                    16.0,
                    8.0,
                    [
                        panel_header(&tokens, "Quick Switch", Some(kbd(&tokens, "⌘K"))).py(12.0),
                        hairline(&tokens).key("inner.hairline"),
                        section_label(&tokens, "Applications"),
                    ],
                ),
                inset(
                    8.0,
                    2.0,
                    [
                        list_row(
                            &tokens,
                            ListRowProps {
                                label: "Terminal",
                                icon: Some(el().key("row.icon").size(14.0, 14.0).fill(tokens.fg)),
                                meta: Some("⌘1"),
                                selected: true,
                                key: Some("row.selected"),
                                ..ListRowProps::default()
                            },
                        ),
                        list_row(
                            &tokens,
                            ListRowProps {
                                label: "Browser",
                                trailing: Some(text("Active").color(tokens.fg_muted)),
                                key: Some("row.plain"),
                                ..ListRowProps::default()
                            },
                        ),
                        list_row(
                            &tokens,
                            ListRowProps {
                                label: "Archived",
                                disabled: true,
                                key: Some("row.disabled"),
                                ..ListRowProps::default()
                            },
                        ),
                    ],
                )
                .py(8.0),
                action_footer(
                    &tokens,
                    &[
                        ActionHint::new("↩", "Open"),
                        ActionHint::new("esc", "Close"),
                    ],
                ),
            ],
        )
    });

    assert!(
        warnings.is_empty(),
        "expected zero overflow warnings (dark={dark}), got: {warnings:?}"
    );

    let header_title = find_by_text(&elements, "Quick Switch");
    let section = find_by_text(&elements, "Applications");
    let inner_hairline = find_by_key(&elements, "inner.hairline");
    let selected_row = find_by_key(&elements, "row.selected");
    let plain_row_label = find_by_text(&elements, "Browser");
    let row_icon = find_by_key(&elements, "row.icon");
    let footer_kbd = find_by_text(&elements, "↩");

    assert_near(header_title.map(|e| e.rect[0]), 16.0, "header title x");
    assert_near(section.map(|e| e.rect[0]), 16.0, "section label x");
    assert_near(inner_hairline.map(|e| e.rect[0]), 16.0, "inner hairline x");
    assert_near(
        inner_hairline.map(|e| e.rect[3]),
        1.0,
        "inner hairline height",
    );
    assert_near(plain_row_label.map(|e| e.rect[0]), 16.0, "row content x");

    assert_near(selected_row.map(|e| e.rect[0]), 8.0, "selected row bleed x");
    assert_near(selected_row.map(|e| e.rect[3]), 30.0, "selected row height");
    assert_near(
        row_icon.map(|e| e.rect[0]),
        18.0,
        "14px icon centered in 18px slot at x=16",
    );

    let footer_kbd_x = footer_kbd.map(|e| e.rect[0]);
    assert!(
        footer_kbd_x.is_some_and(|x| (16.0..=24.0).contains(&x)),
        "footer kbd text x should sit inside the x=16 pill, got {footer_kbd_x:?}"
    );

    let selected_label = find_by_text(&elements, "Terminal");
    assert_eq!(selected_label.and_then(|e| e.text_color), Some(tokens.fg));
    let disabled_label = find_by_text(&elements, "Archived");
    assert_eq!(
        disabled_label.and_then(|e| e.text_color),
        Some(tokens.fg_faint)
    );
}

#[test]
fn overlay_panel_renders_cleanly_in_dark_theme() {
    assert_overlay_panel_layout(&dark_theme(), true);
}

#[test]
fn overlay_panel_renders_cleanly_in_light_theme() {
    assert_overlay_panel_layout(&light_theme(), false);
}

#[test]
fn popover_surface_aligns_inset_and_rows_at_x16() {
    for (theme, dark) in [(dark_theme(), true), (light_theme(), false)] {
        let tokens = ThemeTokens::from_theme(&theme);
        let (elements, warnings) = render_headless((340.0, 320.0), dark, move |_| {
            glass_surface(
                &tokens,
                304.0,
                14.0,
                8.0,
                12.0,
                8.0,
                [
                    inset(
                        8.0,
                        8.0,
                        [
                            panel_header(&tokens, "Sound", None),
                            hairline(&tokens).key("pop.hairline"),
                            section_label(&tokens, "Output"),
                        ],
                    ),
                    list_row(
                        &tokens,
                        ListRowProps {
                            label: "MacBook Pro Speakers",
                            selected: true,
                            key: Some("pop.row"),
                            ..ListRowProps::default()
                        },
                    ),
                    empty_state(&tokens, "No external devices"),
                ],
            )
        });

        assert!(
            warnings.is_empty(),
            "popover overflow warnings (dark={dark}): {warnings:?}"
        );
        assert_near(
            find_by_text(&elements, "Sound").map(|e| e.rect[0]),
            16.0,
            "popover header x",
        );
        assert_near(
            find_by_key(&elements, "pop.hairline").map(|e| e.rect[0]),
            16.0,
            "popover hairline x",
        );
        assert_near(
            find_by_text(&elements, "Output").map(|e| e.rect[0]),
            16.0,
            "popover section x",
        );
        assert_near(
            find_by_text(&elements, "MacBook Pro Speakers").map(|e| e.rect[0]),
            16.0,
            "popover row label x",
        );
        assert!(
            find_by_text(&elements, "No external devices").is_some_and(|e| e.rect[2] > 0.0),
            "empty_state message should render with positive width"
        );
    }
}

#[test]
fn list_row_truncates_long_labels_and_meta_without_overflow_or_icon_crush() {
    let long_label =
        "A very long application entry name that must truncate cleanly inside a compact panel";
    let long_meta =
        "/Users/example/Documents/Projects/really/deep/nested/directory/output-report.txt";

    for (theme, dark) in [(dark_theme(), true), (light_theme(), false)] {
        let tokens = ThemeTokens::from_theme(&theme);
        let (elements, warnings) = render_headless((360.0, 240.0), dark, move |_| {
            glass_surface_with_kind(
                &tokens,
                GlassKind::Glass,
                220.0,
                14.0,
                8.0,
                8.0,
                4.0,
                [
                    list_row(
                        &tokens,
                        ListRowProps {
                            label: long_label,
                            icon: Some(el().key("row.icon.long").size(14.0, 14.0).fill(tokens.fg)),
                            meta: Some("⌘1"),
                            key: Some("row.long_label"),
                            ..ListRowProps::default()
                        },
                    ),
                    list_row(
                        &tokens,
                        ListRowProps {
                            label: "Settings",
                            meta: Some(long_meta),
                            key: Some("row.long_meta"),
                            ..ListRowProps::default()
                        },
                    ),
                    list_row(
                        &tokens,
                        ListRowProps {
                            label: long_label,
                            icon: Some(el().key("row.icon.both").size(14.0, 14.0).fill(tokens.fg)),
                            meta: Some(long_meta),
                            key: Some("row.both_long"),
                            ..ListRowProps::default()
                        },
                    ),
                ],
            )
        });

        assert!(
            warnings.is_empty(),
            "long row overflow warnings (dark={dark}): {warnings:?}"
        );

        let icon_long = find_by_key(&elements, "row.icon.long");
        assert_near(icon_long.map(|e| e.rect[2]), 14.0, "long label icon width");
        let icon_both = find_by_key(&elements, "row.icon.both");
        assert_near(icon_both.map(|e| e.rect[2]), 14.0, "both long icon width");

        let short_meta = find_by_text(&elements, "⌘1");
        assert!(
            short_meta.is_some_and(|e| e.rect[2] >= 12.0),
            "short meta hint should remain visible beside long label: {short_meta:?}"
        );
    }
}

#[test]
fn empty_state_wraps_long_message_within_popover_width() {
    let long_hint = "Location Services permission is required to scan nearby Wi-Fi networks and display signal strength.";

    for (theme, dark) in [(dark_theme(), true), (light_theme(), false)] {
        let tokens = ThemeTokens::from_theme(&theme);
        let (elements, warnings) = render_headless((340.0, 240.0), dark, move |_| {
            glass_surface(
                &tokens,
                304.0,
                14.0,
                8.0,
                12.0,
                8.0,
                [empty_state(&tokens, long_hint)],
            )
        });

        assert!(
            warnings.is_empty(),
            "empty_state overflow warnings (dark={dark}): {warnings:?}"
        );

        let message = find_by_text(&elements, long_hint);
        assert!(message.is_some(), "empty_state message missing");
        if let Some(el) = message {
            assert!(el.wrap, "empty_state text must wrap");
            assert!(
                el.rect[2] <= 288.01,
                "empty_state text width {} must fit inside 304pt popover content (288pt)",
                el.rect[2]
            );
            assert!(
                el.rect[3] > 24.0,
                "long empty_state message should wrap across multiple lines, got height {}",
                el.rect[3]
            );
        }
    }
}

#[test]
fn list_row_preserves_short_meta_and_caps_ultra_long_meta() {
    let long_ssid = "Conference-Room-North-Wing-5GHz-Enterprise-Guest-Network-Extended-SSID";
    let ultra_long_meta =
        "Connected · 866 Mbps · 5 GHz · WPA3 Enterprise · Additional Diagnostic Detail";

    for (theme, dark) in [(dark_theme(), true), (light_theme(), false)] {
        let tokens = ThemeTokens::from_theme(&theme);
        let (elements, warnings) = render_headless((340.0, 240.0), dark, move |_| {
            glass_surface(
                &tokens,
                304.0,
                14.0,
                8.0,
                12.0,
                4.0,
                [
                    list_row(
                        &tokens,
                        ListRowProps {
                            label: long_ssid,
                            meta: Some("Connecting…"),
                            key: Some("row.connecting"),
                            ..ListRowProps::default()
                        },
                    ),
                    list_row(
                        &tokens,
                        ListRowProps {
                            label: long_ssid,
                            meta: Some("866 Mbps"),
                            key: Some("row.speed"),
                            ..ListRowProps::default()
                        },
                    ),
                    list_row(
                        &tokens,
                        ListRowProps {
                            label: long_ssid,
                            meta: Some("Connected"),
                            key: Some("row.connected"),
                            ..ListRowProps::default()
                        },
                    ),
                    list_row(
                        &tokens,
                        ListRowProps {
                            label: long_ssid,
                            meta: Some(ultra_long_meta),
                            key: Some("row.long_meta"),
                            ..ListRowProps::default()
                        },
                    ),
                ],
            )
        });

        assert!(
            warnings.is_empty(),
            "list_row meta overflow warnings (dark={dark}): {warnings:?}"
        );

        for short_meta in ["Connecting…", "866 Mbps", "Connected"] {
            let meta_el = find_by_text(&elements, short_meta);
            assert!(meta_el.is_some(), "missing short meta {short_meta:?}");
            if let Some(el) = meta_el {
                assert!(
                    !el.text_cut,
                    "short meta {short_meta:?} must not be truncated beside a long label (rect={:?})",
                    el.rect
                );
            }
        }

        let long_meta_el = find_by_text(&elements, ultra_long_meta);
        assert!(long_meta_el.is_some(), "missing ultra-long meta");
        if let Some(el) = long_meta_el {
            assert!(
                el.rect[2] <= 120.01,
                "ultra-long meta width {} must be capped at 120pt",
                el.rect[2]
            );
            assert!(
                el.text_cut,
                "ultra-long meta should truncate inside its 120pt cap"
            );
        }

        let truncated_labels = elements
            .iter()
            .filter(|e| e.text.as_deref() == Some(long_ssid))
            .collect::<Vec<_>>();
        assert_eq!(truncated_labels.len(), 4);
        for label_el in truncated_labels {
            assert!(
                label_el.text_cut,
                "long label should shrink and truncate while short meta stays intact"
            );
        }
    }
}

#[test]
fn list_row_with_interactive_false_omits_hover_press_and_pointer_cursor() {
    let tokens = ThemeTokens::from_theme(&dark_theme());
    let mut rt = Runtime::new(
        ViewState {
            build: Box::new(move |_| {
                glass_surface(
                    &tokens,
                    304.0,
                    14.0,
                    8.0,
                    12.0,
                    4.0,
                    [
                        list_row(
                            &tokens,
                            ListRowProps {
                                label: "Interactive Row",
                                key: Some("row.interactive"),
                                ..ListRowProps::default()
                            },
                        )
                        .on_press(|_: &mut ViewState| {}),
                        list_row_with_interactive(
                            &tokens,
                            ListRowProps {
                                label: "Static Info Row",
                                key: Some("row.static"),
                                ..ListRowProps::default()
                            },
                            false,
                        ),
                        list_row_with_interactive(
                            &tokens,
                            ListRowProps {
                                label: "Disabled Row",
                                disabled: true,
                                key: Some("row.disabled"),
                                ..ListRowProps::default()
                            },
                            true,
                        ),
                    ],
                )
                .hit()
            }),
        },
        render_view,
        (340.0, 200.0),
        Env::new(true, 2.0),
    );
    rt.transparent = true;
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(0.0);

    let center_of = |rt: &Runtime<ViewState>, key: &str| -> (f32, f32) {
        let elements = rt.elements();
        let el = find_by_key(&elements, key);
        assert!(el.is_some(), "missing element {key}");
        let r = el.map_or([0.0; 4], |e| e.rect);
        (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5)
    };

    let (ix, iy) = center_of(&rt, "row.interactive");
    rt.pointer_move(ix, iy);
    rt.frame(0.2);
    rt.settle_all();
    rt.frame(0.2);
    assert_eq!(rt.cursor(), Cursor::Pointer);
    let elements = rt.elements();
    let interactive_el = find_by_key(&elements, "row.interactive");
    assert!(
        interactive_el.is_some_and(|e| e.hover > 0.0 && e.effective_fill.is_some()),
        "interactive row should activate hover overlay: {interactive_el:?}"
    );
    rt.pointer_down(ix, iy);
    rt.frame(0.4);
    rt.settle_all();
    rt.frame(0.4);
    let elements = rt.elements();
    let interactive_pressed = find_by_key(&elements, "row.interactive");
    assert!(
        interactive_pressed.is_some_and(|e| e.press > 0.0),
        "interactive row should activate press overlay: {interactive_pressed:?}"
    );
    rt.pointer_up(ix, iy);
    rt.frame(0.6);
    rt.settle_all();
    rt.frame(0.6);

    let (sx, sy) = center_of(&rt, "row.static");
    rt.pointer_move(sx, sy);
    rt.frame(0.8);
    rt.settle_all();
    rt.frame(0.8);
    assert_eq!(rt.cursor(), Cursor::Default);
    let elements = rt.elements();
    let static_el = find_by_key(&elements, "row.static");
    assert!(
        static_el.is_some_and(|e| !e.disabled && e.hover == 0.0 && e.effective_fill.is_none()),
        "static row must not be disabled or activate hover overlay: {static_el:?}"
    );
    let static_label = find_by_text(&elements, "Static Info Row");
    assert_eq!(static_label.and_then(|e| e.text_color), Some(tokens.fg));

    rt.pointer_down(sx, sy);
    rt.frame(1.0);
    rt.settle_all();
    rt.frame(1.0);
    let elements = rt.elements();
    let static_pressed = find_by_key(&elements, "row.static");
    assert!(
        static_pressed.is_some_and(|e| e.press == 0.0 && e.effective_fill.is_none()),
        "static row must not activate press overlay: {static_pressed:?}"
    );
    rt.pointer_up(sx, sy);
    rt.frame(1.2);
    rt.settle_all();
    rt.frame(1.2);

    let (dx, dy) = center_of(&rt, "row.disabled");
    rt.pointer_move(dx, dy);
    rt.frame(1.4);
    rt.settle_all();
    rt.frame(1.4);
    assert_eq!(rt.cursor(), Cursor::Default);
    let elements = rt.elements();
    let disabled_el = find_by_key(&elements, "row.disabled");
    assert!(
        disabled_el.is_some_and(|e| e.disabled && e.hover == 0.0 && e.effective_fill.is_none()),
        "disabled row must omit hover overlay even when interactive=true: {disabled_el:?}"
    );
    let disabled_label = find_by_text(&elements, "Disabled Row");
    assert_eq!(
        disabled_label.and_then(|e| e.text_color),
        Some(tokens.fg_faint)
    );
}
