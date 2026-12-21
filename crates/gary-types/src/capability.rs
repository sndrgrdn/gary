//! Built-in capabilities and `StateHub` topics.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::id::{IdError, PluginId};

macro_rules! capability_table {
    ($($variant:ident => $wire:literal, $host:literal, $topic:literal;)*) => {
        /// Built-in capability exposed to plugins as `@gary/<name>` and/or a state topic.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum CapabilityName {
            $($variant,)*
        }

        impl CapabilityName {
            /// Every built-in capability in declaration order.
            pub const ALL: [Self; 34] = [$(Self::$variant,)*];

            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $wire,)*
                }
            }

            /// Parses a capability name.
            pub fn parse(raw: &str) -> Result<Self, IdError> {
                match raw {
                    $($wire => Ok(Self::$variant),)*
                    _ => Err(IdError::UnknownCapability(raw.to_owned())),
                }
            }

            /// Returns true if this capability exposes a host function module (`@gary/<name>`).
            #[must_use]
            pub const fn has_host_service(self) -> bool {
                match self {
                    $(Self::$variant => $host,)*
                }
            }

            /// Returns true if this capability publishes a subscribable topic in `StateHub`.
            #[must_use]
            pub const fn has_topic(self) -> bool {
                match self {
                    $(Self::$variant => $topic,)*
                }
            }
        }
    };
}

capability_table! {
    Apps => "apps", true, true;
    Audio => "audio", true, true;
    Battery => "battery", false, true;
    Bluetooth => "bluetooth", true, true;
    Brightness => "brightness", true, true;
    Calendar => "calendar", true, true;
    Clipboard => "clipboard", true, true;
    Clock => "clock", false, true;
    ColorPicker => "colorpicker", true, false;
    Dock => "dock", true, false;
    Exec => "exec", true, false;
    Files => "files", true, false;
    Focus => "focus", false, true;
    Hotkeys => "hotkeys", true, false;
    HyperKey => "hyperkey", true, false;
    MediaKeys => "mediakeys", false, false;
    MenuBar => "menubar", true, false;
    Network => "network", true, false;
    Notifications => "notifications", true, true;
    Notify => "notify", true, false;
    NowPlaying => "nowplaying", true, true;
    Paste => "paste", true, false;
    Permissions => "permissions", true, true;
    Power => "power", true, false;
    Screen => "screen", true, false;
    Session => "session", false, true;
    System => "system", false, true;
    Toast => "toast", true, false;
    Tray => "tray", true, true;
    Vision => "vision", true, false;
    Wallpaper => "wallpaper", true, false;
    Weather => "weather", false, true;
    WiFi => "wifi", true, true;
    Wm => "wm", true, true;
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
    /// Wraps `cap` if it publishes a topic, returning `None` otherwise (const-evaluable).
    #[must_use]
    pub const fn try_new(cap: CapabilityName) -> Option<Self> {
        if cap.has_topic() {
            Some(Self(cap))
        } else {
            None
        }
    }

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
