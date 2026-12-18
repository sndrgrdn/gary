//! Built-in capabilities and `StateHub` topics.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::id::{IdError, PluginId};

/// Built-in capability exposed to plugins as `@gary/<name>` and/or a state topic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CapabilityName {
    Apps,
    Audio,
    Battery,
    Bluetooth,
    Brightness,
    Calendar,
    Clipboard,
    Clock,
    ColorPicker,
    Dock,
    Exec,
    Files,
    Focus,
    Hotkeys,
    HyperKey,
    MediaKeys,
    MenuBar,
    Network,
    Notifications,
    Notify,
    NowPlaying,
    Paste,
    Permissions,
    Power,
    Screen,
    Session,
    System,
    Toast,
    Tray,
    Vision,
    Wallpaper,
    WiFi,
}

impl CapabilityName {
    pub const ALL: [Self; 32] = [
        Self::Apps,
        Self::Audio,
        Self::Battery,
        Self::Bluetooth,
        Self::Brightness,
        Self::Calendar,
        Self::Clipboard,
        Self::Clock,
        Self::ColorPicker,
        Self::Dock,
        Self::Exec,
        Self::Files,
        Self::Focus,
        Self::Hotkeys,
        Self::HyperKey,
        Self::MediaKeys,
        Self::MenuBar,
        Self::Network,
        Self::Notifications,
        Self::Notify,
        Self::NowPlaying,
        Self::Paste,
        Self::Permissions,
        Self::Power,
        Self::Screen,
        Self::Session,
        Self::System,
        Self::Toast,
        Self::Tray,
        Self::Vision,
        Self::Wallpaper,
        Self::WiFi,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Apps => "apps",
            Self::Audio => "audio",
            Self::Battery => "battery",
            Self::Bluetooth => "bluetooth",
            Self::Brightness => "brightness",
            Self::Calendar => "calendar",
            Self::Clipboard => "clipboard",
            Self::Clock => "clock",
            Self::ColorPicker => "colorpicker",
            Self::Dock => "dock",
            Self::Exec => "exec",
            Self::Files => "files",
            Self::Focus => "focus",
            Self::Hotkeys => "hotkeys",
            Self::HyperKey => "hyperkey",
            Self::MediaKeys => "mediakeys",
            Self::MenuBar => "menubar",
            Self::Network => "network",
            Self::Notifications => "notifications",
            Self::Notify => "notify",
            Self::NowPlaying => "nowplaying",
            Self::Paste => "paste",
            Self::Permissions => "permissions",
            Self::Power => "power",
            Self::Screen => "screen",
            Self::Session => "session",
            Self::System => "system",
            Self::Toast => "toast",
            Self::Tray => "tray",
            Self::Vision => "vision",
            Self::Wallpaper => "wallpaper",
            Self::WiFi => "wifi",
        }
    }

    /// Parses a capability name.
    pub fn parse(raw: &str) -> Result<Self, IdError> {
        match raw {
            "apps" => Ok(Self::Apps),
            "audio" => Ok(Self::Audio),
            "battery" => Ok(Self::Battery),
            "bluetooth" => Ok(Self::Bluetooth),
            "brightness" => Ok(Self::Brightness),
            "calendar" => Ok(Self::Calendar),
            "clipboard" => Ok(Self::Clipboard),
            "clock" => Ok(Self::Clock),
            "colorpicker" => Ok(Self::ColorPicker),
            "dock" => Ok(Self::Dock),
            "exec" => Ok(Self::Exec),
            "files" => Ok(Self::Files),
            "focus" => Ok(Self::Focus),
            "hotkeys" => Ok(Self::Hotkeys),
            "hyperkey" => Ok(Self::HyperKey),
            "mediakeys" => Ok(Self::MediaKeys),
            "menubar" => Ok(Self::MenuBar),
            "network" => Ok(Self::Network),
            "notifications" => Ok(Self::Notifications),
            "notify" => Ok(Self::Notify),
            "nowplaying" => Ok(Self::NowPlaying),
            "paste" => Ok(Self::Paste),
            "permissions" => Ok(Self::Permissions),
            "power" => Ok(Self::Power),
            "screen" => Ok(Self::Screen),
            "session" => Ok(Self::Session),
            "system" => Ok(Self::System),
            "toast" => Ok(Self::Toast),
            "tray" => Ok(Self::Tray),
            "vision" => Ok(Self::Vision),
            "wallpaper" => Ok(Self::Wallpaper),
            "wifi" => Ok(Self::WiFi),
            _ => Err(IdError::UnknownCapability(raw.to_owned())),
        }
    }

    /// Returns true if this capability exposes a host function module (`@gary/<name>`).
    #[must_use]
    pub const fn has_host_service(self) -> bool {
        !matches!(
            self,
            Self::Battery
                | Self::Clock
                | Self::Focus
                | Self::MediaKeys
                | Self::Session
                | Self::System
        )
    }

    /// Returns true if this capability publishes a subscribable topic in `StateHub`.
    #[must_use]
    pub const fn has_topic(self) -> bool {
        matches!(
            self,
            Self::Apps
                | Self::Audio
                | Self::Battery
                | Self::Bluetooth
                | Self::Brightness
                | Self::Calendar
                | Self::Clipboard
                | Self::Clock
                | Self::Focus
                | Self::Notifications
                | Self::NowPlaying
                | Self::Permissions
                | Self::Session
                | Self::System
                | Self::Tray
                | Self::WiFi
        )
    }
}

impl fmt::Display for CapabilityName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for CapabilityName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for CapabilityName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Capability proven to publish a `StateHub` topic (`cap.has_topic() == true`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TopicCapability(CapabilityName);

impl TopicCapability {
    /// Wraps `cap` if it publishes a topic.
    pub const fn new(cap: CapabilityName) -> Result<Self, IdError> {
        if cap.has_topic() {
            Ok(Self(cap))
        } else {
            Err(IdError::NotATopicCapability(cap))
        }
    }

    #[must_use]
    pub const fn get(self) -> CapabilityName {
        self.0
    }
}

impl fmt::Display for TopicCapability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Topic routed through `StateHub`: either a topic-capable built-in capability or a plugin topic.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Topic {
    Capability(TopicCapability),
    Plugin(PluginId),
}

impl Topic {
    /// Parses either a built-in topic capability name or a `<namespace>.<name>` plugin id.
    pub fn parse(raw: &str) -> Result<Self, IdError> {
        if let Ok(cap) = CapabilityName::parse(raw) {
            return Ok(Self::Capability(TopicCapability::new(cap)?));
        }
        if let Ok(id) = PluginId::parse(raw) {
            return Ok(Self::Plugin(id));
        }
        Err(IdError::UnknownCapability(raw.to_owned()))
    }
}

impl fmt::Display for Topic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Capability(cap) => cap.fmt(f),
            Self::Plugin(id) => id.fmt(f),
        }
    }
}

impl Serialize for Topic {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Topic {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}
