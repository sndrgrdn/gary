//! Built-in 5-section Rune bar renderer (`Left`, `CenterBegin`, notch spacer, `Center`, `CenterEnd`, `Right`).

use std::collections::BTreeMap;

use gary_config::{ShellConfig, Theme};
use gary_script::PluginVm;
use gary_types::{BarBackground, BarSection, DisplayInfo, PluginKind, SlotKey};
use rune::{Cx, El, SystemMaterial, el, row};

/// Renders Gary's built-in 5-section bar for `display` from active bar-widget `PluginVm`s.
pub fn render_builtin_bar<S: 'static>(
    display: &DisplayInfo,
    config: &ShellConfig,
    theme: &Theme,
    vms: &BTreeMap<SlotKey, PluginVm>,
    cx: &Cx<S>,
) -> El {
    let height = theme.bar.height as f32;
    let pad_x = theme.bar.padding_x as f32;
    let gap = theme.spacing.section as f32;

    let mut bar = row().w_full().h(height).px(pad_x).gap(gap);
    if matches!(theme.bar.background, BarBackground::Glassy) {
        bar = bar.system_material(SystemMaterial::Glass);
    }

    for section in BarSection::ALL {
        let mut group = row().gap(theme.spacing.item as f32);
        if let Some(plugins) = config.bar.get(&section) {
            for plugin_id in plugins {
                let key = SlotKey::new(plugin_id.clone(), PluginKind::BarWidget);
                if let Some(vm) = vms.get(&key) {
                    group = group.child(vm.view(cx));
                }
            }
        }
        bar = bar.child(group);
        if section == BarSection::CenterBegin
            && let Some(notch) = display.notch
        {
            bar = bar.child(el().w(notch.width() as f32).h(height));
        }
    }

    bar
}
