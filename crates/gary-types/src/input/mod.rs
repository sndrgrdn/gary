//! Hotkeys, keyboard names, media keys, and Hyper key specifications.

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::invariant::{InvariantViolation, ensure};

/// Validation error for hotkeys, key names, and media keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputError {
    InvalidHotkey(String),
    UnknownKey(String),
    UnknownModifier(String),
    UnknownMediaKey(String),
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHotkey(raw) => write!(
                f,
                "hotkey \"{raw}\" must be unique modifiers and a key, such as ctrl+alt+space"
            ),
            Self::UnknownKey(raw) => write!(f, "unknown key \"{raw}\""),
            Self::UnknownModifier(raw) => write!(f, "unknown modifier \"{raw}\""),
            Self::UnknownMediaKey(raw) => write!(f, "unknown media key \"{raw}\""),
        }
    }
}

impl Error for InputError {}

/// Bitmask of keyboard modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Modifiers(u8);

impl Modifiers {
    pub const NONE: Self = Self(0);
    pub const CMD: Self = Self(1 << 0);
    pub const CTRL: Self = Self(1 << 1);
    pub const ALT: Self = Self(1 << 2);
    pub const SHIFT: Self = Self(1 << 3);
    pub const HYPER: Self = Self(Self::CTRL.0 | Self::ALT.0 | Self::CMD.0);

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Parses a modifier token (`cmd`/`super`/`meta`, `ctrl`/`control`, `alt`/`option`/`opt`, `shift`).
    pub fn parse_one(raw: &str) -> Result<Self, InputError> {
        match raw.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "super" | "meta" => Ok(Self::CMD),
            "ctrl" | "control" => Ok(Self::CTRL),
            "alt" | "opt" | "option" => Ok(Self::ALT),
            "shift" => Ok(Self::SHIFT),
            "hyper" => Ok(Self::HYPER),
            _ => Err(InputError::UnknownModifier(raw.to_owned())),
        }
    }
}

impl fmt::Display for Modifiers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        for (bit, name) in [
            (Self::CTRL, "ctrl"),
            (Self::ALT, "alt"),
            (Self::SHIFT, "shift"),
            (Self::CMD, "cmd"),
        ] {
            if self.contains(bit) {
                if !first {
                    f.write_str("+")?;
                }
                f.write_str(name)?;
                first = false;
            }
        }
        Ok(())
    }
}

/// Canonical key name mapped to a macOS virtual ANSI keycode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyName(&'static str, u16);

macro_rules! key_name_table {
    ($($name:literal, $code:expr, [$($alias:literal),*];)*) => {
        impl KeyName {
            /// Canonical names of every supported ANSI key.
            pub const ALL_NAMES: &'static [&'static str] = &[$($name),*];

            /// Parses a key name (case-insensitive) into its canonical name and macOS ANSI keycode.
            pub fn parse(raw: &str) -> Result<Self, InputError> {
                let key = raw.to_ascii_lowercase();
                let entry = match key.as_str() {
                    $($name $(| $alias)* => ($name, $code as u16),)*
                    _ => return Err(InputError::UnknownKey(raw.to_owned())),
                };
                Ok(Self(entry.0, entry.1))
            }

            #[must_use]
            pub const fn as_str(self) -> &'static str {
                self.0
            }

            #[must_use]
            pub const fn keycode(self) -> u16 {
                self.1
            }
        }
    };
}

key_name_table! {
    "a", 0x00, [];
    "s", 0x01, [];
    "d", 0x02, [];
    "f", 0x03, [];
    "h", 0x04, [];
    "g", 0x05, [];
    "z", 0x06, [];
    "x", 0x07, [];
    "c", 0x08, [];
    "v", 0x09, [];
    "b", 0x0b, [];
    "q", 0x0c, [];
    "w", 0x0d, [];
    "e", 0x0e, [];
    "r", 0x0f, [];
    "y", 0x10, [];
    "t", 0x11, [];
    "1", 0x12, [];
    "2", 0x13, [];
    "3", 0x14, [];
    "4", 0x15, [];
    "6", 0x16, [];
    "5", 0x17, [];
    "equal", 0x18, ["="];
    "9", 0x19, [];
    "7", 0x1a, [];
    "minus", 0x1b, ["-"];
    "8", 0x1c, [];
    "0", 0x1d, [];
    "rightbracket", 0x1e, ["]"];
    "o", 0x1f, [];
    "u", 0x20, [];
    "leftbracket", 0x21, ["["];
    "i", 0x22, [];
    "p", 0x23, [];
    "return", 0x24, ["enter"];
    "l", 0x25, [];
    "j", 0x26, [];
    "quote", 0x27, ["'"];
    "k", 0x28, [];
    "semicolon", 0x29, [";"];
    "backslash", 0x2a, ["\\"];
    "comma", 0x2b, [","];
    "slash", 0x2c, ["/"];
    "n", 0x2d, [];
    "m", 0x2e, [];
    "period", 0x2f, ["."];
    "tab", 0x30, [];
    "space", 0x31, [];
    "grave", 0x32, ["`"];
    "backspace", 0x33, ["delete"];
    "escape", 0x35, ["esc"];
    "f1", 0x7a, [];
    "f2", 0x78, [];
    "f3", 0x63, [];
    "f4", 0x76, [];
    "f5", 0x60, [];
    "f6", 0x61, [];
    "f7", 0x62, [];
    "f8", 0x64, [];
    "f9", 0x65, [];
    "f10", 0x6d, [];
    "f11", 0x67, [];
    "f12", 0x6f, [];
    "f13", 0x69, [];
    "f14", 0x6b, [];
    "f15", 0x71, [];
    "f16", 0x6a, [];
    "f17", 0x40, [];
    "f18", 0x4f, [];
    "f19", 0x50, [];
    "f20", 0x5a, [];
    "home", 0x73, [];
    "pageup", 0x74, [];
    "forwarddelete", 0x75, [];
    "end", 0x77, [];
    "pagedown", 0x79, [];
    "left", 0x7b, [];
    "right", 0x7c, [];
    "down", 0x7d, [];
    "up", 0x7e, [];
}

impl fmt::Display for KeyName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// Global hotkey combination: guaranteed non-empty modifiers plus a canonical key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hotkey {
    modifiers: Modifiers,
    key: KeyName,
}

impl Hotkey {
    /// Constructs a hotkey when `modifiers` is non-empty.
    #[must_use]
    pub const fn new(modifiers: Modifiers, key: KeyName) -> Option<Self> {
        if modifiers.is_empty() {
            None
        } else {
            Some(Self { modifiers, key })
        }
    }

    #[must_use]
    pub const fn modifiers(self) -> Modifiers {
        self.modifiers
    }

    #[must_use]
    pub const fn key(self) -> KeyName {
        self.key
    }

    /// Parses `<mod>+<key>` with unique modifiers and no whitespace (for example `ctrl+alt+space`).
    pub fn parse(raw: &str) -> Result<Self, InputError> {
        if raw.chars().any(char::is_whitespace) {
            return Err(InputError::InvalidHotkey(raw.to_owned()));
        }
        let parts: Vec<&str> = raw.split('+').collect();
        if parts.len() < 2 || parts.iter().any(|p| p.is_empty()) {
            return Err(InputError::InvalidHotkey(raw.to_owned()));
        }
        let Some((&key_raw, mod_parts)) = parts.split_last() else {
            return Err(InputError::InvalidHotkey(raw.to_owned()));
        };
        let mut modifiers = Modifiers::NONE;
        for &m in mod_parts {
            let parsed =
                Modifiers::parse_one(m).map_err(|_| InputError::InvalidHotkey(raw.to_owned()))?;
            if (modifiers.bits() & parsed.bits()) != 0 {
                return Err(InputError::InvalidHotkey(raw.to_owned()));
            }
            modifiers = modifiers.union(parsed);
        }
        let key = KeyName::parse(key_raw).map_err(|_| InputError::InvalidHotkey(raw.to_owned()))?;
        Self::new(modifiers, key).ok_or_else(|| InputError::InvalidHotkey(raw.to_owned()))
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}+{}", self.modifiers, self.key)
    }
}

impl Serialize for Hotkey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Hotkey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Interceptable macOS NX media keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MediaKey {
    VolumeUp,
    VolumeDown,
    Mute,
    BrightnessUp,
    BrightnessDown,
    Play,
    Next,
    Previous,
    IlluminationUp,
    IlluminationDown,
}

impl MediaKey {
    pub const ALL: [Self; 10] = [
        Self::VolumeUp,
        Self::VolumeDown,
        Self::Mute,
        Self::BrightnessUp,
        Self::BrightnessDown,
        Self::Play,
        Self::Next,
        Self::Previous,
        Self::IlluminationUp,
        Self::IlluminationDown,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::VolumeUp => "volume-up",
            Self::VolumeDown => "volume-down",
            Self::Mute => "mute",
            Self::BrightnessUp => "brightness-up",
            Self::BrightnessDown => "brightness-down",
            Self::Play => "play",
            Self::Next => "next",
            Self::Previous => "previous",
            Self::IlluminationUp => "illumination-up",
            Self::IlluminationDown => "illumination-down",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, InputError> {
        match raw {
            "volume-up" => Ok(Self::VolumeUp),
            "volume-down" => Ok(Self::VolumeDown),
            "mute" => Ok(Self::Mute),
            "brightness-up" => Ok(Self::BrightnessUp),
            "brightness-down" => Ok(Self::BrightnessDown),
            "play" => Ok(Self::Play),
            "next" => Ok(Self::Next),
            "previous" => Ok(Self::Previous),
            "illumination-up" => Ok(Self::IlluminationUp),
            "illumination-down" => Ok(Self::IlluminationDown),
            _ => Err(InputError::UnknownMediaKey(raw.to_owned())),
        }
    }

    /// Maps a macOS `NX_KEYTYPE_*` hardware media key code to [`MediaKey`].
    #[must_use]
    pub const fn from_nx_code(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::VolumeUp),
            1 => Some(Self::VolumeDown),
            2 => Some(Self::BrightnessUp),
            3 => Some(Self::BrightnessDown),
            7 => Some(Self::Mute),
            16 => Some(Self::Play),
            17 | 19 => Some(Self::Next),
            18 | 20 => Some(Self::Previous),
            21 => Some(Self::IlluminationUp),
            22 => Some(Self::IlluminationDown),
            _ => None,
        }
    }

    /// Decodes macOS `NX_SYSDEFINED` subtype-8 `data1` into `(key, is_down, is_repeat)`.
    #[must_use]
    pub const fn decode_nx_data(data1: i64) -> Option<(Self, bool, bool)> {
        let flags = data1 & 0xFFFF;
        let state = (flags & 0xFF00) >> 8;
        if state != 0x0A && state != 0x0B {
            return None;
        }
        let code = ((data1 >> 16) & 0xFFFF) as u32;
        let Some(key) = Self::from_nx_code(code) else {
            return None;
        };
        Some((key, state == 0x0A, (flags & 0x1) != 0))
    }
}

/// Decoded hardware media-key event emitted by the OS event tap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MediaKeyEvent {
    pub key: MediaKey,
    pub down: bool,
    pub is_repeat: bool,
    pub modifiers: Modifiers,
}

/// Tracks held intercepted media keys so matching key-up events stay swallowed even if claims change mid-hold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaKeyGate {
    held: BTreeSet<MediaKey>,
}

impl MediaKeyGate {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns true if this event should be swallowed instead of forwarded to macOS.
    pub fn swallows(&mut self, key: MediaKey, down: bool, intercepted: bool) -> bool {
        if !down {
            return self.held.remove(&key);
        }
        if intercepted {
            self.held.insert(key);
        }
        intercepted
    }

    /// Clears all held-key tracking after the tap is disabled so keys cannot stay stuck.
    pub fn clear_held(&mut self) {
        self.held.clear();
    }

    /// Verifies the held set stays bounded and contains only known media keys.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.held.len() <= MediaKey::ALL.len(),
            "MediaKeyGate",
            || {
                format!(
                    "holds {} keys but only {} exist",
                    self.held.len(),
                    MediaKey::ALL.len()
                )
            },
        )?;
        for key in &self.held {
            ensure(MediaKey::ALL.contains(key), "MediaKeyGate", || {
                format!("unknown held media key {}", key.as_str())
            })?;
        }
        Ok(())
    }
}

impl fmt::Display for MediaKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for MediaKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for MediaKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

mod hyperkey;

pub use hyperkey::*;
