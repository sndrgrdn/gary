//! Built-in 5-section bar layout (notched and non-notched) shared identically between live Rune
//! overlay rendering and headless `gary tree` / `gary capture`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gary_config::Theme;
use gary_types::{BarBackground, BarSection, DisplayInfo, PluginId, Rgba};
use gary_ui::ThemeTokens;

use crate::driver::{RenderCtx, SlotRuntime};
use crate::symbols::PlatformSymbolProvider;
use crate::ui_lower::{IconCache, SymbolResolver, UiEventSink};

pub(crate) fn symbol_resolver(provider: &Arc<PlatformSymbolProvider>) -> SymbolResolver {
    let provider = Arc::clone(provider);
    Arc::new(move |name, size| provider.resolve(name, size))
}

/// Owned snapshot of one display's bar layout and live widget runtimes for headless Rune rendering.
pub(crate) struct BarSnapshot {
    pub(crate) display: DisplayInfo,
    pub(crate) height: f32,
    pub(crate) theme: Theme,
    pub(crate) tokens: ThemeTokens,
    pub(crate) sections: BTreeMap<BarSection, Vec<(PluginId, SlotRuntime)>>,
    pub(crate) open_panels: BTreeSet<PluginId>,
    pub(crate) symbols: Option<SymbolResolver>,
    pub(crate) icon_cache: Option<std::rc::Rc<std::cell::RefCell<IconCache>>>,
}

impl BarSnapshot {
    pub(crate) fn render<S: 'static>(&self, cx: &mut rune::Cx<S>) -> rune::El {
        self.render_inner(cx, false, |_| None)
    }

    pub(crate) fn render_with_sinks<S: 'static>(
        &self,
        cx: &mut rune::Cx<S>,
        sink_for: impl FnMut(&PluginId) -> Option<UiEventSink>,
    ) -> rune::El {
        self.render_inner(cx, true, sink_for)
    }

    fn render_inner<S: 'static>(
        &self,
        _cx: &mut rune::Cx<S>,
        live_hover: bool,
        mut sink_for: impl FnMut(&PluginId) -> Option<UiEventSink>,
    ) -> rune::El {
        let render_sec = |section: BarSection, item_gap: f32| {
            let mut group = rune::row()
                .key(bar_section_key(section))
                .h_full()
                .center_y()
                .gap(item_gap);
            if let Some(entries) = self.sections.get(&section) {
                for (plugin, runtime) in entries {
                    let sink = sink_for(plugin);
                    let readonly_hover = (!live_hover).then(|| runtime.hovered_marquees_snapshot());
                    let hovered_marquees = if live_hover {
                        Some(runtime.hovered_marquees())
                    } else {
                        readonly_hover.as_ref()
                    };
                    group = group.child(runtime.render_bar_el(
                        plugin,
                        &self.tokens,
                        RenderCtx {
                            sink,
                            symbols: self.symbols.as_ref(),
                            artwork_cache: None,
                            artwork_url: None,
                            icon_cache: self.icon_cache.as_ref(),
                            hovered_marquees,
                            scroll_accums: None,
                            panel_open: self.open_panels.contains(plugin),
                        },
                    ));
                }
            }
            group
        };
        let has_vms = |section: BarSection| {
            self.sections
                .get(&section)
                .is_some_and(|vms| !vms.is_empty())
        };
        build_bar_el(&self.display, &self.theme, self.height, render_sec, has_vms)
    }
}

pub(crate) fn default_surface_size(surface: &str, bar_height: f32) -> (f32, f32) {
    if surface == "bar" {
        (320.0, bar_height.max(32.0))
    } else {
        (640.0, 640.0)
    }
}

/// Converts a resolved Gary color into a Rune render color.
pub(crate) fn rgba_to_rune_color(color: Rgba) -> rune::Color {
    rune::Color::srgba_u8(
        (color.r().clamp(0.0, 1.0) * 255.0).round() as u8,
        (color.g().clamp(0.0, 1.0) * 255.0).round() as u8,
        (color.b().clamp(0.0, 1.0) * 255.0).round() as u8,
        (color.a().clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

pub(crate) fn bar_widget_key(plugin: &str) -> String {
    format!("widget:{plugin}/bar-widget:render")
}

pub(crate) fn parse_bar_widget_key(key: &str) -> Option<&str> {
    key.strip_prefix("widget:")
        .and_then(|rest| rest.strip_suffix("/bar-widget:render"))
}

pub(crate) const fn bar_section_key(section: BarSection) -> &'static str {
    match section {
        BarSection::Left => "bar.left",
        BarSection::CenterBegin => "bar.center-begin",
        BarSection::Center => "bar.center",
        BarSection::CenterEnd => "bar.center-end",
        BarSection::Right => "bar.right",
    }
}

pub(crate) fn build_bar_el(
    display: &DisplayInfo,
    theme: &Theme,
    height: f32,
    mut render_section: impl FnMut(BarSection, f32) -> rune::El,
    has_vms: impl Fn(BarSection) -> bool,
) -> rune::El {
    let pad_x = theme.bar.padding_x as f32;
    let section_gap = theme.spacing.section as f32;
    let item_gap = theme.spacing.item as f32;
    let mut row_content = rune::row().w_full().h(height).center_y();
    let bg_rgba = theme
        .colors
        .get("background")
        .copied()
        .unwrap_or(Rgba::from_u8(20, 20, 24, 255));
    let bg_color = rgba_to_rune_color(bg_rgba);

    let left = render_section(BarSection::Left, item_gap);
    let center_begin = render_section(BarSection::CenterBegin, item_gap);
    let center = render_section(BarSection::Center, item_gap);
    let center_end = render_section(BarSection::CenterEnd, item_gap);
    let right = render_section(BarSection::Right, item_gap);

    if let Some(notch) = display.notch {
        let left_w = (notch.left as f32).max(0.0);
        let notch_w = (notch.width() as f32).max(0.0);
        let left_wing = rune::row()
            .key("bar.left-wing")
            .w(left_w)
            .h_full()
            .pl(pad_x)
            .pr(item_gap)
            .center_y()
            .child(left)
            .child(rune::spacer())
            .child(center_begin);

        let mut after_notch = rune::row().h_full().center_y().gap(section_gap);
        if has_vms(BarSection::Center) {
            after_notch = after_notch.child(center);
        }
        if has_vms(BarSection::CenterEnd) {
            after_notch = after_notch.child(center_end);
        }
        let right_wing = rune::row()
            .key("bar.right-wing")
            .grow(1.0)
            .h_full()
            .pl(item_gap)
            .pr(pad_x)
            .center_y()
            .child(after_notch)
            .child(rune::spacer())
            .child(right);

        row_content = row_content
            .child(left_wing)
            .child(rune::el().key("bar.notch-gap").w(notch_w).h_full())
            .child(right_wing);
    } else {
        let left_wing = rune::row()
            .key("bar.left-wing")
            .grow(1.0)
            .h_full()
            .pl(pad_x)
            .pr(section_gap)
            .center_y()
            .child(left)
            .child(rune::spacer())
            .child(center_begin);
        let right_wing = rune::row()
            .key("bar.right-wing")
            .grow(1.0)
            .h_full()
            .pl(section_gap)
            .pr(pad_x)
            .center_y()
            .child(center_end)
            .child(rune::spacer())
            .child(right);

        row_content = row_content.child(left_wing).child(center).child(right_wing);
    }
    match theme.bar.background {
        BarBackground::Glassy => {
            // Apply the backing tint on an inner child layer over CABackdropLayer
            // (falling back to NSVisualEffectView.underWindowBackground if unavailable).
            let tint_alpha = (theme.bar.glassy_alpha as f32).clamp(0.0, 0.35);
            let is_dark = bg_rgba.relative_luminance() < 0.45;
            let backdrop_params = if is_dark {
                rune::MaterialParams::new()
                    .blur(gary_ui::BAR_GLASS_BLUR)
                    .saturation(gary_ui::BAR_GLASS_SATURATION)
                    .brightness(gary_ui::BAR_DARK_BRIGHTNESS)
                    .macos_material(rune::MacVisualEffectMaterial::UnderWindowBackground)
            } else {
                rune::MaterialParams::new()
                    .blur(gary_ui::BAR_GLASS_BLUR)
                    .saturation(gary_ui::BAR_GLASS_SATURATION)
                    .brightness(gary_ui::BAR_LIGHT_BRIGHTNESS)
                    .lift(gary_ui::BAR_LIGHT_LIFT)
                    .macos_material(rune::MacVisualEffectMaterial::UnderWindowBackground)
            };
            let hairline_color = if is_dark {
                rune::Color::srgba_u8(255, 255, 255, 16)
            } else {
                rune::Color::srgba_u8(0, 0, 0, 18)
            };
            rune::el()
                .key("bar.root")
                .w_full()
                .h(height)
                .system_material_with(rune::SystemMaterial::Backdrop, backdrop_params)
                .child(
                    row_content
                        .key("bar.tint")
                        .fill(bg_color.alpha(tint_alpha))
                        .box_shadow(rune::Shadow {
                            x: 0.0,
                            y: -1.0,
                            blur: 0.0,
                            spread: 0.0,
                            color: hairline_color,
                            inset: true,
                        }),
                )
        }
        BarBackground::Solid => row_content.key("bar.root").fill(bg_color),
        BarBackground::None => row_content.key("bar.root"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    #[tear_pbt::test]
    fn parse_bar_widget_key_roundtrips_and_rejects_hostile_keys() {
        let seg = gens::vec(gens::u8_range(b'a'..=b'z'), 1..=8);
        let g = gens::tuple((
            seg.clone(),
            seg,
            gens::constant_from([
                "",
                "bar.root",
                "widget:",
                "js:user.clock/bar-widget:render",
                "wasm:user.clock/bar-widget:render",
                "rust:user.clock/bar-widget:render",
                "widget:user.clock/menu:render",
                "widget:user.clock/bar-widget:render:extra",
                "prefix:widget:user.clock/bar-widget:render",
            ]),
        ));
        property(g, |_cx, (a, b, hostile)| {
            let raw = format!(
                "{}.{}",
                String::from_utf8_lossy(&a),
                String::from_utf8_lossy(&b)
            );
            let Ok(id) = PluginId::parse(&raw) else {
                return;
            };
            let key = bar_widget_key(id.as_str());
            prop_assert_eq!(parse_bar_widget_key(&key), Some(id.as_str()));
            prop_assert_eq!(parse_bar_widget_key(hostile), None);
        })
        .check();
    }

    #[tear_pbt::test]
    fn glassy_bar_honors_translucent_tint_alpha_in_light_and_dark_themes() {
        let gpu = rune::render::Gpu::headless();
        let mut renderer = rune::render::Renderer::new(&gpu.device, rune::render::OFFSCREEN_FORMAT);
        let target = rune::render::Offscreen::new(&gpu.device, 400, 32);
        let Ok(id) = gary_types::DisplayId::parse("main") else {
            panic!("valid display id");
        };
        let display = DisplayInfo {
            id,
            index: 0,
            frame: gary_types::Rect::new(0.0, 0.0, 400.0, 800.0),
            band: 32.0,
            notch: None,
            refresh_rate: 60,
        };
        let palettes = gens::constant_from([
            (
                Rgba::from_u8(238, 238, 238, 255),
                Rgba::from_u8(68, 68, 68, 255),
            ),
            (
                Rgba::from_u8(242, 236, 188, 255),
                Rgba::from_u8(84, 84, 100, 255),
            ),
            (
                Rgba::from_u8(22, 22, 30, 255),
                Rgba::from_u8(229, 233, 240, 255),
            ),
        ]);
        let alphas = gens::constant_from([0.0f64, 0.14, 0.28, 0.35, 0.90]);
        property(gens::tuple((palettes, alphas)), |_cx, ((bg, fg), alpha)| {
            let mut theme = Theme::from_palette(&gary_config::Palette::default());
            theme.colors.insert("background".to_owned(), bg);
            theme.colors.insert("foreground".to_owned(), fg);
            theme.bar.background = BarBackground::Glassy;
            theme.bar.glassy_alpha = alpha;

            let mut rt = rune::Runtime::new(
                (display.clone(), theme),
                |(display, theme), _cx| {
                    build_bar_el(display, theme, 32.0, |_, _| rune::row(), |_| false)
                },
                (400.0, 32.0),
                rune::Env::new(true, 1.0),
            );
            rt.transparent = true;
            rt.settle_all();
            let _ = rt.frame(0.0);

            let els = rt.elements();
            let root_idx = els
                .iter()
                .position(|e| e.key.as_deref() == Some("bar.root"));
            let tint = els.iter().find(|e| e.key.as_deref() == Some("bar.tint"));
            let (Some(root_idx), Some(tint)) = (root_idx, tint) else {
                panic!("missing bar.root or bar.tint element");
            };
            prop_assert_eq!(tint.parent, Some(root_idx));

            let expected = (alpha as f32).clamp(0.0, 0.35);
            prop_assert!((tint.fill.a - expected).abs() <= 1.0 / 255.0 + 1e-4);
            prop_assert!(tint.fill.a <= 0.35 + 1.0 / 255.0);

            renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
            let buf = target.read(&gpu.device);
            let off = (16 * 400 + 200) * 4;
            let px = [buf[off], buf[off + 1], buf[off + 2], buf[off + 3]];
            prop_assert!(px[3] > 0);
        })
        .check();
    }
}
