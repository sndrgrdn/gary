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
    pub(crate) contrast_fg: Option<Rgba>,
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
        cx: &mut rune::Cx<S>,
        live_hover: bool,
        mut sink_for: impl FnMut(&PluginId) -> Option<UiEventSink>,
    ) -> rune::El {
        if matches!(self.theme.bar.background, BarBackground::None)
            && let Some(color) = self.contrast_fg
        {
            cx.foreground(rgba_to_rune_color(color));
        }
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
        (640.0, 560.0)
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
    let mut bar = rune::row().key("bar.root").w_full().h(height).center_y();
    let bg_rgba = theme
        .colors
        .get("background")
        .copied()
        .unwrap_or(Rgba::from_u8(20, 20, 24, 255));
    let bg_color = rgba_to_rune_color(bg_rgba);
    match theme.bar.background {
        BarBackground::Glassy => {
            let tint_alpha = (theme.bar.glassy_alpha as f32).clamp(0.0, 0.35);
            bar = bar
                .fill(bg_color.alpha(tint_alpha))
                .system_material(rune::SystemMaterial::Glass);
        }
        BarBackground::Solid => {
            bar = bar.fill(bg_color);
        }
        BarBackground::None => {}
    }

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

        bar = bar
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

        bar = bar.child(left_wing).child(center).child(right_wing);
    }
    bar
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
}
