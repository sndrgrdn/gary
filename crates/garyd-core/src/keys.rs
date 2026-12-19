//! Declarative `keys.toml` configuration for `garyd` (Hyper key + built-in shortcuts).

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use gary_types::{Hotkey, HyperKeySpec, HyperKeyTap, HyperKeyTrigger, Modifiers};
use serde::{Deserialize, Serialize};

/// Action executed directly by `garyd` when a built-in shortcut fires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShortcutAction {
    /// Activate (or reopen/launch) a macOS application by bundle ID, `.app` path, or name.
    Activate(String),
    /// Broadcast a named action event (e.g. `"gary-launcher:toggle"`) on the `garyd` bus.
    Emit(String),
}

/// Parsed `keys.toml` configuration owned by `garyd`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeysConfig {
    pub hyper: Option<HyperKeySpec>,
    pub shortcuts: BTreeMap<Hotkey, ShortcutAction>,
}

/// Parse error for `keys.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeysConfigError {
    Toml(String),
    InvalidHyperKey(String),
    InvalidHotkey { raw: String, reason: String },
    EmptyTarget { hotkey: String },
}

impl fmt::Display for KeysConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Toml(msg) => write!(f, "invalid keys.toml: {msg}"),
            Self::InvalidHyperKey(msg) => write!(f, "invalid [hyper] config: {msg}"),
            Self::InvalidHotkey { raw, reason } => {
                write!(f, "invalid shortcut \"{raw}\": {reason}")
            }
            Self::EmptyTarget { hotkey } => {
                write!(f, "shortcut \"{hotkey}\" must specify a non-empty target")
            }
        }
    }
}

impl Error for KeysConfigError {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawKeysConfig {
    #[serde(default)]
    hyper: Option<RawHyperConfig>,
    #[serde(default)]
    shortcuts: BTreeMap<String, ShortcutAction>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHyperConfig {
    #[serde(default = "default_caps_lock")]
    key: String,
    #[serde(default)]
    shift: bool,
    #[serde(default)]
    tap: Option<String>,
    #[serde(default = "default_tap_threshold_ms", alias = "tapThresholdMs")]
    tap_threshold_ms: u64,
}

fn default_caps_lock() -> String {
    "capsLock".to_owned()
}

const fn default_tap_threshold_ms() -> u64 {
    200
}

impl KeysConfig {
    /// Parses a `keys.toml` document into validated `HyperKeySpec` and `Hotkey` bindings.
    pub fn parse_toml(raw: &str) -> Result<Self, KeysConfigError> {
        let parsed: RawKeysConfig =
            toml::from_str(raw).map_err(|e| KeysConfigError::Toml(e.to_string()))?;

        let hyper = match parsed.hyper {
            Some(h) => {
                let trigger = HyperKeyTrigger::parse(&h.key)
                    .map_err(|e| KeysConfigError::InvalidHyperKey(e.to_string()))?;
                let tap = match h.tap {
                    Some(t) if !t.trim().is_empty() => Some(
                        HyperKeyTap::parse(t.trim())
                            .map_err(|e| KeysConfigError::InvalidHyperKey(e.to_string()))?,
                    ),
                    _ => None,
                };
                let modifiers = if h.shift {
                    Modifiers::HYPER.union(Modifiers::SHIFT)
                } else {
                    Modifiers::HYPER
                };
                Some(HyperKeySpec {
                    trigger,
                    tap,
                    modifiers,
                    tap_threshold_ms: h.tap_threshold_ms.clamp(20, 2_000),
                })
            }
            None => None,
        };

        let mut shortcuts = BTreeMap::new();
        for (raw_hotkey, action) in parsed.shortcuts {
            let hk = Hotkey::parse(&raw_hotkey).map_err(|e| KeysConfigError::InvalidHotkey {
                raw: raw_hotkey.clone(),
                reason: e.to_string(),
            })?;
            let target = match &action {
                ShortcutAction::Activate(s) | ShortcutAction::Emit(s) => s,
            };
            if target.trim().is_empty() {
                return Err(KeysConfigError::EmptyTarget { hotkey: raw_hotkey });
            }
            shortcuts.insert(hk, action);
        }

        Ok(Self { hyper, shortcuts })
    }
}
