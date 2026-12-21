//! Headless Rune layout tests for remaining `gary-ui` Tinted Glass components.

use std::collections::BTreeMap;

use gary_config::{BarTheme, FontTheme, Palette, RadiusTheme, SpacingTheme, Theme};
use gary_types::Rgba;
use gary_ui::{
    GlassKind, ListRowProps, ThemeTokens, glass_surface_with_kind, hairline,
    list_row_with_interactive, panel_header, section_label,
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

fn find_by_key<'a>(elements: &'a [ElementInfo], key: &str) -> Option<&'a ElementInfo> {
    elements.iter().find(|e| e.key.as_deref() == Some(key))
}

fn find_by_text<'a>(elements: &'a [ElementInfo], content: &str) -> Option<&'a ElementInfo> {
    elements.iter().find(|e| e.text.as_deref() == Some(content))
}

#[test]
fn glass_surface_renders_header_hairline_section_and_rows() {
    for (theme, dark) in [(dark_theme(), true), (light_theme(), false)] {
        let tokens = ThemeTokens::from_theme(&theme);
        let mut rt = Runtime::new(
            ViewState {
                build: Box::new(move |_| {
                    glass_surface_with_kind(
                        &tokens,
                        GlassKind::Popover,
                        304.0,
                        14.0,
                        8.0,
                        12.0,
                        8.0,
                        [
                            panel_header(
                                &tokens,
                                "Sound",
                                Some(text("50%").color(tokens.fg_muted)),
                            ),
                            hairline(&tokens).key("h"),
                            section_label(&tokens, "Output"),
                            list_row_with_interactive(
                                &tokens,
                                ListRowProps {
                                    label: "Speakers",
                                    icon: Some(el().size(14.0, 14.0).fill(tokens.fg)),
                                    selected: true,
                                    key: Some("row"),
                                    ..ListRowProps::default()
                                },
                                true,
                            ),
                        ],
                    )
                }),
            },
            render_view,
            (340.0, 240.0),
            Env::new(dark, 2.0),
        );
        rt.transparent = true;
        let _ = rt.step_headless(0.0);
        rt.settle_all();
        assert!(rt.overflow_warnings().is_empty());
        let elements = &rt.elements();
        assert!(find_by_text(elements, "Sound").is_some());
        assert!(find_by_key(elements, "h").is_some_and(|e| (e.rect[3] - 1.0).abs() < 0.01));
        assert!(find_by_text(elements, "Output").is_some());
        assert!(find_by_key(elements, "row").is_some_and(|e| (e.rect[3] - 30.0).abs() < 0.01));
    }
}

#[test]
fn list_row_with_interactive_false_omits_hover_press_and_pointer_cursor() {
    let tokens = ThemeTokens::from_theme(&dark_theme());
    let mut rt = Runtime::new(
        ViewState {
            build: Box::new(move |_| {
                glass_surface_with_kind(
                    &tokens,
                    GlassKind::Popover,
                    304.0,
                    14.0,
                    8.0,
                    12.0,
                    4.0,
                    [
                        list_row_with_interactive(
                            &tokens,
                            ListRowProps {
                                label: "Interactive Row",
                                key: Some("row.interactive"),
                                ..ListRowProps::default()
                            },
                            true,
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
    let settle = |rt: &mut Runtime<ViewState>, t: f64| {
        rt.frame(t);
        rt.settle_all();
        rt.frame(t);
    };
    settle(&mut rt, 0.0);

    let center_of = |rt: &Runtime<ViewState>, key: &str| -> (f32, f32) {
        let elements = &rt.elements();
        let r = find_by_key(elements, key).map_or([0.0; 4], |e| e.rect);
        (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5)
    };

    let (ix, iy) = center_of(&rt, "row.interactive");
    rt.pointer_move(ix, iy);
    settle(&mut rt, 0.2);
    assert_eq!(rt.cursor(), Cursor::Pointer);
    assert!(
        find_by_key(&rt.elements(), "row.interactive")
            .is_some_and(|e| e.hover > 0.0 && e.effective_fill.is_some())
    );

    let (sx, sy) = center_of(&rt, "row.static");
    rt.pointer_move(sx, sy);
    settle(&mut rt, 0.4);
    assert_eq!(rt.cursor(), Cursor::Default);
    assert!(
        find_by_key(&rt.elements(), "row.static")
            .is_some_and(|e| !e.disabled && e.hover == 0.0 && e.effective_fill.is_none())
    );

    let (dx, dy) = center_of(&rt, "row.disabled");
    rt.pointer_move(dx, dy);
    settle(&mut rt, 0.6);
    assert_eq!(rt.cursor(), Cursor::Default);
    assert!(
        find_by_key(&rt.elements(), "row.disabled")
            .is_some_and(|e| e.disabled && e.hover == 0.0 && e.effective_fill.is_none())
    );
}
