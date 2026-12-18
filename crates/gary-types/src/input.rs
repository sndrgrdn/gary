//! Hotkeys, keyboard names, media keys, and Hyper key specifications.

use std::error::Error;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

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

impl KeyName {
    /// Parses a key name (case-insensitive) into its canonical name and macOS ANSI keycode.
    pub fn parse(raw: &str) -> Result<Self, InputError> {
        let key = raw.to_ascii_lowercase();
        let entry = match key.as_str() {
            "a" => ("a", 0x00),
            "s" => ("s", 0x01),
            "d" => ("d", 0x02),
            "f" => ("f", 0x03),
            "h" => ("h", 0x04),
            "g" => ("g", 0x05),
            "z" => ("z", 0x06),
            "x" => ("x", 0x07),
            "c" => ("c", 0x08),
            "v" => ("v", 0x09),
            "b" => ("b", 0x0b),
            "q" => ("q", 0x0c),
            "w" => ("w", 0x0d),
            "e" => ("e", 0x0e),
            "r" => ("r", 0x0f),
            "y" => ("y", 0x10),
            "t" => ("t", 0x11),
            "1" => ("1", 0x12),
            "2" => ("2", 0x13),
            "3" => ("3", 0x14),
            "4" => ("4", 0x15),
            "6" => ("6", 0x16),
            "5" => ("5", 0x17),
            "equal" | "=" => ("equal", 0x18),
            "9" => ("9", 0x19),
            "7" => ("7", 0x1a),
            "minus" | "-" => ("minus", 0x1b),
            "8" => ("8", 0x1c),
            "0" => ("0", 0x1d),
            "rightbracket" | "]" => ("rightbracket", 0x1e),
            "o" => ("o", 0x1f),
            "u" => ("u", 0x20),
            "leftbracket" | "[" => ("leftbracket", 0x21),
            "i" => ("i", 0x22),
            "p" => ("p", 0x23),
            "return" | "enter" => ("return", 0x24),
            "l" => ("l", 0x25),
            "j" => ("j", 0x26),
            "quote" | "'" => ("quote", 0x27),
            "k" => ("k", 0x28),
            "semicolon" | ";" => ("semicolon", 0x29),
            "backslash" | "\\" => ("backslash", 0x2a),
            "comma" | "," => ("comma", 0x2b),
            "slash" | "/" => ("slash", 0x2c),
            "n" => ("n", 0x2d),
            "m" => ("m", 0x2e),
            "period" | "." => ("period", 0x2f),
            "tab" => ("tab", 0x30),
            "space" => ("space", 0x31),
            "grave" | "`" => ("grave", 0x32),
            "delete" | "backspace" => ("backspace", 0x33),
            "escape" | "esc" => ("escape", 0x35),
            "f17" => ("f17", 0x40),
            "f18" => ("f18", 0x4f),
            "f19" => ("f19", 0x50),
            "f20" => ("f20", 0x5a),
            "f5" => ("f5", 0x60),
            "f6" => ("f6", 0x61),
            "f7" => ("f7", 0x62),
            "f3" => ("f3", 0x63),
            "f8" => ("f8", 0x64),
            "f9" => ("f9", 0x65),
            "f11" => ("f11", 0x67),
            "f13" => ("f13", 0x69),
            "f16" => ("f16", 0x6a),
            "f14" => ("f14", 0x6b),
            "f10" => ("f10", 0x6d),
            "f12" => ("f12", 0x6f),
            "f15" => ("f15", 0x71),
            "home" => ("home", 0x73),
            "pageup" => ("pageup", 0x74),
            "forwarddelete" => ("forwarddelete", 0x75),
            "f4" => ("f4", 0x76),
            "end" => ("end", 0x77),
            "f2" => ("f2", 0x78),
            "pagedown" => ("pagedown", 0x79),
            "f1" => ("f1", 0x7a),
            "left" => ("left", 0x7b),
            "right" => ("right", 0x7c),
            "down" => ("down", 0x7d),
            "up" => ("up", 0x7e),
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
            if modifiers.contains(parsed) {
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

    /// Decodes a macOS `NX_KEYTYPE_*` code.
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

/// Configuration for a Hyper key hold (for example Caps Lock -> Ctrl+Alt+Cmd, tap -> Escape).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HyperKeySpec {
    pub trigger_keycode: u16,
    pub tap_key: Option<KeyName>,
    pub modifiers: Modifiers,
    pub tap_threshold_ms: u64,
}

impl Default for HyperKeySpec {
    fn default() -> Self {
        Self {
            trigger_keycode: 0x4f,
            tap_key: KeyName::parse("escape").ok(),
            modifiers: Modifiers::CTRL.union(Modifiers::ALT).union(Modifiers::CMD),
            tap_threshold_ms: 200,
        }
    }
}
