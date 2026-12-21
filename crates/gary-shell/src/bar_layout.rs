//! Built-in 5-section bar layout (notched and non-notched) shared identically between live Rune
//! overlay rendering and headless `gary tree` / `gary capture`.

use std::collections::BTreeMap;
use std::sync::Arc;

use gary_config::Theme;
use gary_script::SymbolProvider;
use gary_types::{BarBackground, BarSection, DisplayInfo, PluginId, PluginKind, Rgba};
use gary_ui::ThemeTokens;
use gary_wasm::{SymbolResolver, UiEventSink};

use crate::driver::{SlotRuntime, WasmRenderCtx};

pub(crate) fn symbol_resolver(provider: &Arc<dyn SymbolProvider>) -> SymbolResolver {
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
    pub(crate) contrast_fg: Option<Rgba>,
    pub(crate) symbols: Option<SymbolResolver>,
}

impl BarSnapshot {
    pub(crate) fn render<S: 'static>(&self, cx: &mut rune::Cx<S>) -> rune::El {
        self.render_with_sinks(cx, |_| None)
    }

    pub(crate) fn render_with_sinks<S: 'static>(
        &self,
        cx: &mut rune::Cx<S>,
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
                    let sink = runtime.is_wasm().then(|| sink_for(plugin)).flatten();
                    group = group.child(runtime.render_bar_el(
                        plugin,
                        &self.tokens,
                        cx,
                        WasmRenderCtx {
                            sink,
                            symbols: self.symbols.as_ref(),
                            artwork_cache: None,
                            failure_sink: None,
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

pub(crate) const fn default_size_for_kind(kind: PluginKind, bar_height: f32) -> (f32, f32) {
    match kind {
        PluginKind::BarWidget => (320.0, bar_height.max(32.0)),
        PluginKind::Bar => (1512.0, bar_height.max(32.0)),
        PluginKind::Panel | PluginKind::Overlay | PluginKind::Menu | PluginKind::Service => {
            (640.0, 560.0)
        }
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

pub(crate) fn wasm_bar_widget_key(plugin: &PluginId) -> String {
    format!("wasm:{plugin}/bar-widget:render")
}

pub(crate) fn parse_bar_widget_key(key: &str) -> Option<&str> {
    key.strip_prefix("js:")
        .or_else(|| key.strip_prefix("wasm:"))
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
    let bg_color = rune::Color::srgba_u8(
        (bg_rgba.r().clamp(0.0, 1.0) * 255.0).round() as u8,
        (bg_rgba.g().clamp(0.0, 1.0) * 255.0).round() as u8,
        (bg_rgba.b().clamp(0.0, 1.0) * 255.0).round() as u8,
        (bg_rgba.a().clamp(0.0, 1.0) * 255.0).round() as u8,
    );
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
    fn parse_bar_widget_key_roundtrips_wasm_and_rejects_hostile_keys() {
        let seg = gens::vec(gens::u8_range(b'a'..=b'z'), 1..=8);
        let g = gens::tuple((
            seg.clone(),
            seg,
            gens::constant_from([
                "",
                "bar.root",
                "wasm:",
                "js:",
                "rust:user.clock/bar-widget:render",
                "wasm:user.clock/menu:render",
                "wasm:user.clock/bar-widget:render:extra",
                "prefix:wasm:user.clock/bar-widget:render",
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
            let wasm_key = wasm_bar_widget_key(&id);
            prop_assert_eq!(parse_bar_widget_key(&wasm_key), Some(id.as_str()));

            let js_key = format!("js:{id}/bar-widget:render");
            prop_assert_eq!(parse_bar_widget_key(&js_key), Some(id.as_str()));

            prop_assert_eq!(parse_bar_widget_key(hostile), None);
        })
        .check();
    }
}
