//! Hegel generators for `gary-config`.

use std::collections::{BTreeMap, BTreeSet};

use gary_types::{BarSection, PluginOrigin, generators as tg};
use hegel::{TestCase, generators as gs};

use crate::{PackageSource, Palette, PluginManifest, ShellConfig};

#[hegel::composite]
pub fn package_sources(tc: &TestCase) -> PackageSource {
    let hosts: &[&str] = &["github.com", "gitlab.com"];
    let owners: &[&str] = &["sndrgrdn", "anomalyco", "user1"];
    let repos: &[&str] = &["gary-plugins", "widgets", "desk-pack"];
    match tc.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
        0 => {
            let repo = format!(
                "{}/{}/{}",
                tc.draw(gs::sampled_from(hosts)),
                tc.draw(gs::sampled_from(owners)),
                tc.draw(gs::sampled_from(repos)),
            );
            let reference = if tc.draw(gs::booleans()) {
                Some(
                    tc.draw(gs::sampled_from(&["main", "v1.0.0", "dev"][..]))
                        .to_owned(),
                )
            } else {
                None
            };
            PackageSource::Git { repo, reference }
        }
        1 => {
            let names: &[&str] = &["gary-clock", "@gary/widgets", "@user/bar-pack"];
            let name = tc.draw(gs::sampled_from(names)).to_owned();
            let version = if tc.draw(gs::booleans()) {
                Some(
                    tc.draw(gs::sampled_from(&["1.0.0", "2.3.4-beta.1", "latest"][..]))
                        .to_owned(),
                )
            } else {
                None
            };
            PackageSource::Npm { name, version }
        }
        _ => {
            let dirs: &[&str] = &["/tmp/plug-a", "./local/widgets", "my-plugins"];
            PackageSource::Path(tc.draw(gs::sampled_from(dirs)).to_owned())
        }
    }
}

#[hegel::composite]
pub fn palettes(tc: &TestCase) -> Palette {
    let keys: &[&str] = &["background", "foreground", "accent", "good", "warn", "bad"];
    let mut lines = Vec::new();
    for &k in keys {
        if tc.draw(gs::booleans()) {
            let c = tc.draw(tg::rgba_colors());
            lines.push(format!("{k} = \"{}\"", c.to_hex()));
        }
    }
    Palette::parse_toml(&lines.join("\n")).unwrap_or_default()
}

#[hegel::composite]
pub fn valid_manifests(tc: &TestCase) -> PluginManifest {
    let mut id = tc.draw(tg::plugin_ids());
    let origin = if id.is_reserved() {
        PluginOrigin::Builtin
    } else if tc.draw(gs::weighted_booleans(0.15)) {
        id = gary_types::PluginId::builtin("sample").unwrap_or(id);
        PluginOrigin::Builtin
    } else {
        PluginOrigin::User
    };
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
    let mut kinds = BTreeSet::new();
    for _ in 0..count {
        kinds.insert(tc.draw(tg::plugin_kinds()));
    }
    let exts: &[&str] = &[".ts", ".tsx", ".js", ".jsx"];
    let mut entry_points = BTreeMap::new();
    let mut surfaces = BTreeMap::new();
    let mut surface_idx = 0usize;
    for &kind in &kinds {
        let ext = tc.draw(gs::sampled_from(exts));
        entry_points.insert(kind, format!("{}{ext}", kind.as_str()));
        if kind.is_surface() {
            let mut set = BTreeSet::new();
            let sname = format!("surf-{surface_idx}");
            surface_idx += 1;
            if let Ok(parsed) = gary_types::SurfaceName::parse(&sname) {
                set.insert(parsed);
            }
            surfaces.insert(kind, set);
        }
    }
    let mut uses = BTreeMap::new();
    let mut subscribes = BTreeMap::new();
    for &kind in &kinds {
        if tc.draw(gs::booleans()) {
            let cap = tc.draw(tg::capability_names());
            if cap.has_host_service() {
                let mut set = BTreeSet::new();
                set.insert(cap);
                uses.insert(kind, set);
            }
        }
        if tc.draw(gs::booleans()) {
            let mut set = BTreeSet::new();
            set.insert(tc.draw(tg::topics()));
            subscribes.insert(kind, set);
        }
    }
    let mut hotkeys = BTreeMap::new();
    if tc.draw(gs::booleans()) {
        hotkeys.insert("toggle".to_owned(), tc.draw(tg::hotkeys()));
    }
    let mut mediakeys = BTreeSet::new();
    if tc.draw(gs::booleans()) {
        mediakeys.insert(tc.draw(tg::media_keys()));
    }
    PluginManifest {
        schema_version: crate::manifest::SCHEMA_VERSION,
        id: id.clone(),
        name: id.to_string(),
        origin,
        kinds,
        entry_points,
        uses,
        subscribes,
        surfaces,
        hotkeys,
        mediakeys,
        keep_loaded: BTreeSet::new(),
        default_settings: BTreeMap::new(),
    }
}

#[hegel::composite]
pub fn shell_configs(tc: &TestCase) -> ShellConfig {
    let mut bar: BTreeMap<BarSection, Vec<gary_types::PluginId>> = BTreeMap::new();
    for section in BarSection::ALL {
        bar.insert(section, Vec::new());
    }
    let mut used = BTreeSet::new();
    let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(6));
    for _ in 0..n {
        let id = tc.draw(tg::plugin_ids());
        if used.insert(id.clone()) {
            let sec = tc.draw(tg::bar_sections());
            if let Some(list) = bar.get_mut(&sec) {
                list.push(id);
            }
        }
    }
    let mut enabled = used;
    let extra = tc.draw(gs::integers::<usize>().min_value(0).max_value(3));
    for _ in 0..extra {
        enabled.insert(tc.draw(tg::plugin_ids()));
    }
    let mut packages = Vec::new();
    let mut seen_pkg = BTreeSet::new();
    let pkg_n = tc.draw(gs::integers::<usize>().min_value(0).max_value(3));
    for _ in 0..pkg_n {
        let p = tc.draw(package_sources());
        if seen_pkg.insert(p.identity()) {
            packages.push(p);
        }
    }
    ShellConfig {
        bar,
        enabled,
        settings: BTreeMap::new(),
        packages,
        reveal_menu_bar: tc.draw(gs::booleans()),
    }
}
