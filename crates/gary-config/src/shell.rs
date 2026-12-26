//! `shell.json` parsing and validation: bar sections, enabled plugins, and settings.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

use gary_types::{BarSection, InvariantViolation, PluginId, ensure};
use serde::{Deserialize, Serialize};

/// Error validating `shell.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellConfigError {
    InvalidJson(String),
    DuplicateBarPlugin(PluginId),
}

impl fmt::Display for ShellConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson(msg) => write!(f, "invalid shell.json: {msg}"),
            Self::DuplicateBarPlugin(id) => {
                write!(f, "plugin {id} appears more than once in bar sections")
            }
        }
    }
}

impl Error for ShellConfigError {}

/// Validated `shell.json` configuration.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellConfig {
    pub bar: BTreeMap<BarSection, Vec<PluginId>>,
    pub enabled: BTreeSet<PluginId>,
    pub settings: BTreeMap<PluginId, BTreeMap<String, serde_json::Value>>,
    pub reveal_menu_bar: bool,
}

impl Default for ShellConfig {
    fn default() -> Self {
        let mut bar = BTreeMap::new();
        for section in BarSection::ALL {
            bar.insert(section, Vec::new());
        }
        Self {
            bar,
            enabled: BTreeSet::new(),
            settings: BTreeMap::new(),
            reveal_menu_bar: true,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawShellConfig {
    #[serde(default)]
    bar: BTreeMap<BarSection, Vec<PluginId>>,
    #[serde(default)]
    enabled: Vec<PluginId>,
    #[serde(default)]
    settings: BTreeMap<PluginId, BTreeMap<String, serde_json::Value>>,
    #[serde(default = "default_true")]
    reveal_menu_bar: bool,
}

const fn default_true() -> bool {
    true
}

impl ShellConfig {
    /// Compiled-in Shell layout enabling all built-in plugins in their fixed Menu Bar sections.
    #[must_use]
    pub fn builtin() -> Self {
        const SECTIONS: [(BarSection, &[&str]); 5] = [
            (BarSection::Left, &["gary.menu", "gary.wm"]),
            (BarSection::CenterBegin, &["gary.now-playing"]),
            (BarSection::Center, &[]),
            (
                BarSection::CenterEnd,
                &["gary.indicators", "gary.clock", "gary.weather"],
            ),
            (
                BarSection::Right,
                &[
                    "gary.agents",
                    "gary.audio",
                    "gary.bluetooth",
                    "gary.network",
                    "gary.monitor",
                    "gary.power",
                ],
            ),
        ];
        const EXTRA_ENABLED: &[&str] = &["gary.osd"];

        let mut bar = BTreeMap::new();
        let mut enabled = BTreeSet::new();
        for (section, ids) in SECTIONS {
            let mut list = Vec::with_capacity(ids.len());
            for raw in ids {
                if let Ok(id) = PluginId::parse(raw) {
                    enabled.insert(id.clone());
                    list.push(id);
                }
            }
            bar.insert(section, list);
        }
        for raw in EXTRA_ENABLED {
            if let Ok(id) = PluginId::parse(raw) {
                enabled.insert(id);
            }
        }
        Self {
            bar,
            enabled,
            settings: BTreeMap::new(),
            reveal_menu_bar: true,
        }
    }

    /// Parses and validates `shell.json`.
    pub fn parse_json(raw: &str) -> Result<Self, ShellConfigError> {
        let parsed: RawShellConfig =
            serde_json::from_str(raw).map_err(|e| ShellConfigError::InvalidJson(e.to_string()))?;
        let mut bar = BTreeMap::new();
        let mut seen_bar = BTreeSet::new();
        for section in BarSection::ALL {
            let list = parsed.bar.get(&section).cloned().unwrap_or_default();
            for id in &list {
                if !seen_bar.insert(id.clone()) {
                    return Err(ShellConfigError::DuplicateBarPlugin(id.clone()));
                }
            }
            bar.insert(section, list);
        }

        let mut enabled: BTreeSet<PluginId> = parsed.enabled.into_iter().collect();
        // Every widget placed on the bar is implicitly enabled.
        enabled.extend(seen_bar);

        Ok(Self {
            bar,
            enabled,
            settings: parsed.settings,
            reveal_menu_bar: parsed.reveal_menu_bar,
        })
    }

    /// Verifies bar-uniqueness and implicit enablement.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let mut seen_bar = BTreeSet::new();
        for section in BarSection::ALL {
            let Some(list) = self.bar.get(&section) else {
                return Err(InvariantViolation::new(
                    "ShellConfig",
                    format!("missing bar section {section:?}"),
                ));
            };
            for id in list {
                ensure(seen_bar.insert(id), "ShellConfig", || {
                    format!("duplicate bar widget {id}")
                })?;
                ensure(self.enabled.contains(id), "ShellConfig", || {
                    format!("bar widget {id} is not in enabled set")
                })?;
            }
        }
        Ok(())
    }
}
