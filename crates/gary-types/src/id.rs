//! Validated domain identifiers, plugin kinds, and surface addresses.

use crate::capability::CapabilityName;

use std::error::Error;
use std::fmt;
use std::num::NonZeroI32;
use std::str::FromStr;
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Validation error for identifiers and addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdError {
    InvalidPluginId(String),
    InvalidSurfaceName(String),
    InvalidSurfaceAddress(String),
    InvalidDisplayId,
    UnknownPluginKind(String),
    UnknownCapability(String),
    UnknownPermission(String),
    NotATopicCapability(CapabilityName),
}

impl fmt::Display for IdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPluginId(raw) => write!(f, "invalid plugin id \"{raw}\""),
            Self::InvalidSurfaceName(raw) => write!(
                f,
                "surface name \"{raw}\" must be lowercase ASCII letters, digits, and hyphens"
            ),
            Self::InvalidSurfaceAddress(raw) => write!(f, "invalid surface address \"{raw}\""),
            Self::InvalidDisplayId => f.write_str(
                "display id must be non-empty printable ASCII/UTF-8 without control chars",
            ),
            Self::UnknownPluginKind(raw) => write!(f, "unknown plugin kind \"{raw}\""),
            Self::UnknownCapability(raw) => write!(f, "unknown capability \"{raw}\""),
            Self::UnknownPermission(raw) => write!(f, "unknown permission \"{raw}\""),
            Self::NotATopicCapability(c) => write!(f, "capability {c} does not publish a topic"),
        }
    }
}

impl Error for IdError {}

/// Positive OS process identifier.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pid(NonZeroI32);

impl Pid {
    /// Creates a `Pid` when `raw > 0`.
    #[must_use]
    pub const fn new(raw: i32) -> Option<Self> {
        match NonZeroI32::new(raw) {
            Some(v) if v.get() > 0 => Some(Self(v)),
            _ => None,
        }
    }

    #[must_use]
    pub const fn get(self) -> i32 {
        self.0.get()
    }
}

impl fmt::Display for Pid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl fmt::Debug for Pid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pid({})", self.0)
    }
}

/// Validated non-empty display identifier without whitespace or control characters.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DisplayId(Arc<str>);

impl DisplayId {
    /// Parses a display identifier (1..=256 bytes, no whitespace or control characters).
    pub fn parse(raw: impl Into<String>) -> Result<Self, IdError> {
        let s = raw.into();
        if s.is_empty() || s.len() > 256 || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(IdError::InvalidDisplayId);
        }
        Ok(Self(Arc::from(s)))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Parses a `"cg-<u32>"` CoreGraphics display identifier, returning `None` otherwise.
    #[must_use]
    pub fn cg_id(&self) -> Option<u32> {
        let raw = self.0.strip_prefix("cg-")?;
        if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        raw.parse().ok()
    }
}

impl Serialize for DisplayId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl fmt::Display for DisplayId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for DisplayId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(raw).map_err(serde::de::Error::custom)
    }
}

/// Validated plugin identifier (`<namespace>.<name>[.<more>...]`, max 128 ASCII chars).
///
/// Each `.`-separated segment starts with an ASCII lowercase letter or digit and contains only
/// lowercase ASCII letters, digits, or `-`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PluginId(Arc<str>);

impl PluginId {
    pub const MAX_LEN: usize = 128;

    /// Parses and validates a plugin identifier.
    pub fn parse(raw: &str) -> Result<Self, IdError> {
        if raw.len() > Self::MAX_LEN {
            return Err(IdError::InvalidPluginId(raw.to_owned()));
        }
        let mut segments = 0usize;
        for seg in raw.split('.') {
            segments += 1;
            let bytes = seg.as_bytes();
            let Some(&first) = bytes.first() else {
                return Err(IdError::InvalidPluginId(raw.to_owned()));
            };
            if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
                return Err(IdError::InvalidPluginId(raw.to_owned()));
            }
            if !bytes
                .iter()
                .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                return Err(IdError::InvalidPluginId(raw.to_owned()));
            }
        }
        if segments < 2 {
            return Err(IdError::InvalidPluginId(raw.to_owned()));
        }
        Ok(Self(Arc::from(raw)))
    }

    /// Creates a reserved built-in `gary.<name>` identifier.
    pub fn builtin(name: &str) -> Result<Self, IdError> {
        Self::parse(&format!("gary.{name}"))
    }

    /// Returns true when the identifier uses the reserved `gary.` namespace.
    #[must_use]
    pub fn is_reserved(&self) -> bool {
        self.0.starts_with("gary.")
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Serialize for PluginId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl fmt::Display for PluginId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for PluginId {
    type Err = IdError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl<'de> Deserialize<'de> for PluginId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Validated surface name within a plugin (`main` by default).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SurfaceName(Arc<str>);

impl SurfaceName {
    pub const MAIN: &'static str = "main";
    pub const MAX_LEN: usize = 64;

    /// Returns the default `"main"` surface name.
    #[must_use]
    pub fn main() -> Self {
        static MAIN: OnceLock<Arc<str>> = OnceLock::new();
        Self(Arc::clone(MAIN.get_or_init(|| Arc::from(Self::MAIN))))
    }

    /// Parses a surface name: 1..=64 chars, starting with `[a-z0-9]`, containing `[a-z0-9-]`.
    pub fn parse(raw: &str) -> Result<Self, IdError> {
        let bytes = raw.as_bytes();
        let Some(&first) = bytes.first() else {
            return Err(IdError::InvalidSurfaceName(raw.to_owned()));
        };
        if bytes.len() > Self::MAX_LEN
            || !(first.is_ascii_lowercase() || first.is_ascii_digit())
            || !bytes
                .iter()
                .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(IdError::InvalidSurfaceName(raw.to_owned()));
        }
        Ok(Self(Arc::from(raw)))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn is_main(&self) -> bool {
        self.as_str() == Self::MAIN
    }
}

impl Serialize for SurfaceName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl fmt::Display for SurfaceName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for SurfaceName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Address of a surface: `<plugin>` (shorthand for `<plugin>:main`) or `<plugin>:<surface>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SurfaceAddress {
    pub plugin: PluginId,
    pub surface: SurfaceName,
}

impl SurfaceAddress {
    /// Creates an address targeting a plugin's `"main"` surface.
    #[must_use]
    pub fn main(plugin: PluginId) -> Self {
        Self {
            plugin,
            surface: SurfaceName::main(),
        }
    }

    /// Creates an address targeting a named surface.
    #[must_use]
    pub fn new(plugin: PluginId, surface: SurfaceName) -> Self {
        Self { plugin, surface }
    }

    /// Parses `<plugin>` or `<plugin>:<surface>`.
    pub fn parse(raw: &str) -> Result<Self, IdError> {
        match raw.split_once(':') {
            Some((p, s)) => {
                let plugin = PluginId::parse(p)
                    .map_err(|_| IdError::InvalidSurfaceAddress(raw.to_owned()))?;
                let surface = SurfaceName::parse(s)
                    .map_err(|_| IdError::InvalidSurfaceAddress(raw.to_owned()))?;
                Ok(Self { plugin, surface })
            }
            None => {
                let plugin = PluginId::parse(raw)
                    .map_err(|_| IdError::InvalidSurfaceAddress(raw.to_owned()))?;
                Ok(Self::main(plugin))
            }
        }
    }
}

impl fmt::Display for SurfaceAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.surface.is_main() {
            write!(f, "{}", self.plugin)
        } else {
            write!(f, "{}:{}", self.plugin, self.surface)
        }
    }
}

impl Serialize for SurfaceAddress {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for SurfaceAddress {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Role a plugin entry point fulfills in the shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PluginKind {
    BarWidget,
    Bar,
    Panel,
    Overlay,
    Menu,
    Service,
}

impl PluginKind {
    pub const ALL: [Self; 6] = [
        Self::BarWidget,
        Self::Bar,
        Self::Panel,
        Self::Overlay,
        Self::Menu,
        Self::Service,
    ];

    /// Order in which kinds receive broadcast handlers such as hotkeys.
    pub const HANDLER_ORDER: [Self; 6] = [
        Self::Service,
        Self::Panel,
        Self::Overlay,
        Self::Menu,
        Self::Bar,
        Self::BarWidget,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BarWidget => "bar-widget",
            Self::Bar => "bar",
            Self::Panel => "panel",
            Self::Overlay => "overlay",
            Self::Menu => "menu",
            Self::Service => "service",
        }
    }

    /// Parses the manifest wire name.
    pub fn parse(raw: &str) -> Result<Self, IdError> {
        match raw {
            "bar-widget" => Ok(Self::BarWidget),
            "bar" => Ok(Self::Bar),
            "panel" => Ok(Self::Panel),
            "overlay" => Ok(Self::Overlay),
            "menu" => Ok(Self::Menu),
            "service" => Ok(Self::Service),
            _ => Err(IdError::UnknownPluginKind(raw.to_owned())),
        }
    }

    /// Returns true for on-demand mounted surface kinds.
    #[must_use]
    pub const fn is_surface(self) -> bool {
        matches!(self, Self::Panel | Self::Overlay | Self::Menu)
    }

    /// Returns true when an unhandled key dismisses this surface kind.
    #[must_use]
    pub fn hides_on_unhandled_key(self, key: &str) -> bool {
        key == "escape" && matches!(self, Self::Menu | Self::Overlay)
    }
}

impl fmt::Display for PluginKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for PluginKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for PluginKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Unique key identifying one running or stopped plugin VM slot.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SlotKey {
    pub plugin: PluginId,
    pub kind: PluginKind,
}

impl SlotKey {
    #[must_use]
    pub const fn new(plugin: PluginId, kind: PluginKind) -> Self {
        Self { plugin, kind }
    }
}

impl fmt::Display for SlotKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.plugin, self.kind)
    }
}

/// Whether a plugin is bundled with Gary or installed by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginOrigin {
    Builtin,
    User,
}
