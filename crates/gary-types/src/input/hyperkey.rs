//! Pure Hyper Key trigger, tap, and modifier-chording state machine.

use super::{InputError, KeyName, Modifiers};
use crate::invariant::{InvariantViolation, ensure};

/// Virtual keycode for macOS Caps Lock (`kVK_CapsLock`).
pub const CAPS_LOCK_KEYCODE: u16 = 0x39;
/// Virtual keycode for macOS F18 (`kVK_F18`), used as the remapped target of Caps Lock.
pub const F18_KEYCODE: u16 = 0x4f;
/// HID usage for Keyboard Caps Lock (`0x7_0000_0039`).
pub const HID_USAGE_CAPS_LOCK: u64 = 0x7_0000_0039;
/// HID usage for Keyboard F18 (`0x7_0000_006D`).
pub const HID_USAGE_F18: u64 = 0x7_0000_006D;

/// macOS `CGEventFlags` bitmasks matching logical + device-dependent left-side modifier bits.
pub mod hyper_flags {
    pub const CAPS_LOCK: u64 = 0x10000;
    pub const SHIFT: u64 = 0x20000 | 0x02;
    pub const HYPER: u64 = 0x40000 | 0x80000 | 0x100000 | 0x01 | 0x20 | 0x08;
    pub const FUNCTION: u64 = 0x800000;
}

/// One HID keyboard modifier mapping entry (`HIDKeyboardModifierMappingSrc` -> `Dst`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HyperKeyMapping {
    pub source: u64,
    pub destination: u64,
}

impl HyperKeyMapping {
    pub const CAPS_LOCK_TO_F18: Self = Self {
        source: HID_USAGE_CAPS_LOCK,
        destination: HID_USAGE_F18,
    };

    #[must_use]
    pub const fn is_caps_lock(self) -> bool {
        self.source == HID_USAGE_CAPS_LOCK
    }

    /// Computes updated keyboard mappings claiming Caps Lock -> F18 while preserving unrelated
    /// entries. Returns `None` when the keyboard already has the exact Caps Lock -> F18 mapping.
    #[must_use]
    pub fn claim_caps_lock(mappings: &[Self]) -> Option<(Vec<Self>, Vec<Self>)> {
        let caps: Vec<Self> = mappings
            .iter()
            .copied()
            .filter(|m| m.is_caps_lock())
            .collect();
        if caps.as_slice() == [Self::CAPS_LOCK_TO_F18] {
            return None;
        }
        let mut next: Vec<Self> = mappings
            .iter()
            .copied()
            .filter(|m| !m.is_caps_lock())
            .collect();
        next.push(Self::CAPS_LOCK_TO_F18);
        let replaced: Vec<Self> = caps
            .into_iter()
            .filter(|m| *m != Self::CAPS_LOCK_TO_F18)
            .collect();
        Some((next, replaced))
    }

    /// Computes restored keyboard mappings releasing Caps Lock -> F18 and re-inserting `replaced`.
    /// Returns `None` if another app already changed the Caps Lock mapping.
    #[must_use]
    pub fn restore_caps_lock(mappings: &[Self], replaced: &[Self]) -> Option<Vec<Self>> {
        let caps: Vec<Self> = mappings
            .iter()
            .copied()
            .filter(|m| m.is_caps_lock())
            .collect();
        if caps.as_slice() != [Self::CAPS_LOCK_TO_F18] {
            return None;
        }
        let mut next: Vec<Self> = mappings
            .iter()
            .copied()
            .filter(|m| !m.is_caps_lock())
            .collect();
        next.extend_from_slice(replaced);
        Some(next)
    }
}

/// Side-specific modifier keys that can serve as a Hyper trigger without affecting the opposite side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ModifierSide {
    LeftCommand,
    RightCommand,
    LeftOption,
    RightOption,
    LeftControl,
    RightControl,
    LeftShift,
    RightShift,
    Fn,
}

impl ModifierSide {
    pub const ALL: [Self; 9] = [
        Self::LeftCommand,
        Self::RightCommand,
        Self::LeftOption,
        Self::RightOption,
        Self::LeftControl,
        Self::RightControl,
        Self::LeftShift,
        Self::RightShift,
        Self::Fn,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LeftCommand => "leftCommand",
            Self::RightCommand => "rightCommand",
            Self::LeftOption => "leftOption",
            Self::RightOption => "rightOption",
            Self::LeftControl => "leftControl",
            Self::RightControl => "rightControl",
            Self::LeftShift => "leftShift",
            Self::RightShift => "rightShift",
            Self::Fn => "fn",
        }
    }

    #[must_use]
    pub const fn keycode(self) -> u16 {
        match self {
            Self::LeftCommand => 0x37,
            Self::RightCommand => 0x36,
            Self::LeftOption => 0x3a,
            Self::RightOption => 0x3d,
            Self::LeftControl => 0x3b,
            Self::RightControl => 0x3e,
            Self::LeftShift => 0x38,
            Self::RightShift => 0x3c,
            Self::Fn => 0x3f,
        }
    }

    /// Returns `(own_device_bit, other_side_device_bit, logical_modifier_mask)`.
    #[must_use]
    pub const fn flag_bits(self) -> (u64, u64, u64) {
        match self {
            Self::LeftCommand => (0x08, 0x10, 0x100000),
            Self::RightCommand => (0x10, 0x08, 0x100000),
            Self::LeftOption => (0x20, 0x40, 0x80000),
            Self::RightOption => (0x40, 0x20, 0x80000),
            Self::LeftControl => (0x01, 0x2000, 0x40000),
            Self::RightControl => (0x2000, 0x01, 0x40000),
            Self::LeftShift => (0x02, 0x04, 0x20000),
            Self::RightShift => (0x04, 0x02, 0x20000),
            Self::Fn => (hyper_flags::FUNCTION, 0, hyper_flags::FUNCTION),
        }
    }

    pub fn parse(raw: &str) -> Result<Self, InputError> {
        match raw {
            "leftCommand" => Ok(Self::LeftCommand),
            "rightCommand" => Ok(Self::RightCommand),
            "leftOption" => Ok(Self::LeftOption),
            "rightOption" => Ok(Self::RightOption),
            "leftControl" => Ok(Self::LeftControl),
            "rightControl" => Ok(Self::RightControl),
            "leftShift" => Ok(Self::LeftShift),
            "rightShift" => Ok(Self::RightShift),
            "fn" => Ok(Self::Fn),
            _ => Err(InputError::UnknownKey(raw.to_owned())),
        }
    }
}

/// Physical key configured to act as Hyper while held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum HyperKeyTrigger {
    #[default]
    CapsLock,
    Side(ModifierSide),
    Key(KeyName),
}

impl HyperKeyTrigger {
    pub fn parse(raw: &str) -> Result<Self, InputError> {
        if raw == "capsLock" {
            return Ok(Self::CapsLock);
        }
        if let Ok(side) = ModifierSide::parse(raw) {
            return Ok(Self::Side(side));
        }
        KeyName::parse(raw).map(Self::Key)
    }

    #[must_use]
    pub const fn keycode(self) -> u16 {
        match self {
            Self::CapsLock => F18_KEYCODE,
            Self::Side(side) => side.keycode(),
            Self::Key(kn) => kn.keycode(),
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CapsLock => "capsLock",
            Self::Side(side) => side.as_str(),
            Self::Key(kn) => kn.as_str(),
        }
    }

    #[must_use]
    pub const fn is_caps_lock(self) -> bool {
        matches!(self, Self::CapsLock)
    }

    #[must_use]
    pub const fn stripping(self, flags: u64) -> u64 {
        match self {
            Self::CapsLock => flags & !hyper_flags::CAPS_LOCK,
            Self::Side(side) => {
                let (own, other, modifier) = side.flag_bits();
                let drop_mod = if (flags & other) == 0 { !modifier } else { !0 };
                (flags & !own) & drop_mod
            }
            Self::Key(_) => flags,
        }
    }

    #[must_use]
    pub const fn is_side_down(self, flags: u64) -> bool {
        match self {
            Self::Side(side) => (flags & side.flag_bits().0) != 0,
            Self::CapsLock | Self::Key(_) => false,
        }
    }
}

/// Action emitted when the Hyper key is tapped cleanly within `tap_threshold_ms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HyperKeyTap {
    CapsLock,
    Key(KeyName),
}

impl HyperKeyTap {
    pub fn parse(raw: &str) -> Result<Self, InputError> {
        if raw == "capsLock" {
            return Ok(Self::CapsLock);
        }
        KeyName::parse(raw).map(Self::Key)
    }
}

/// Configuration for a Hyper key hold (default: Caps Lock -> Ctrl+Alt+Cmd, no tap key).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HyperKeySpec {
    pub trigger: HyperKeyTrigger,
    pub tap: Option<HyperKeyTap>,
    pub modifiers: Modifiers,
    pub tap_threshold_ms: u64,
}

impl Default for HyperKeySpec {
    fn default() -> Self {
        Self {
            trigger: HyperKeyTrigger::CapsLock,
            tap: None,
            modifiers: Modifiers::HYPER,
            tap_threshold_ms: 200,
        }
    }
}

/// Keyboard event classified for [`HyperKeyGate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HyperKeyEvent {
    KeyDown { keycode: u16, autorepeat: bool },
    KeyUp { keycode: u16 },
    FlagsChanged { keycode: u16 },
}

/// Pure transition decision produced by [`HyperKeyGate::decide`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HyperKeyDecision {
    Pass,
    Drop,
    Flags(u64),
    Modifier(u64),
    Tap { flags: u64, tap: HyperKeyTap },
    Remap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HyperKeyState {
    Released,
    Tapping { since_ns: u64 },
    Held,
    AwaitingCapsLockLoopback,
}

/// Explicit state machine translating raw keyboard events into Hyper modifier chords and clean taps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HyperKeyGate {
    spec: HyperKeySpec,
    state: HyperKeyState,
}

impl HyperKeyGate {
    #[must_use]
    pub const fn new(spec: HyperKeySpec) -> Self {
        Self {
            spec,
            state: HyperKeyState::Released,
        }
    }

    #[must_use]
    pub const fn spec(&self) -> HyperKeySpec {
        self.spec
    }

    /// Replaces the active spec, releasing any in-flight press when the trigger or tap changes.
    pub fn set_spec(&mut self, spec: HyperKeySpec) {
        if self.spec.trigger != spec.trigger || self.spec.tap != spec.tap {
            self.state = HyperKeyState::Released;
        }
        self.spec = spec;
    }

    #[must_use]
    pub const fn is_held(&self) -> bool {
        matches!(
            self.state,
            HyperKeyState::Tapping { .. } | HyperKeyState::Held
        )
    }

    /// Releases any held or awaiting Hyper state and reports whether Hyper was active.
    pub fn let_go(&mut self) -> bool {
        let was_held = self.is_held();
        self.state = HyperKeyState::Released;
        was_held
    }

    /// Verifies states carry only data valid for the active spec.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        match self.state {
            HyperKeyState::Released | HyperKeyState::Held => Ok(()),
            HyperKeyState::Tapping { .. } => {
                ensure(self.spec.tap.is_some(), "HyperKeyGate", || {
                    "tapping state requires a configured tap action".into()
                })
            }
            HyperKeyState::AwaitingCapsLockLoopback => ensure(
                matches!(self.spec.tap, Some(HyperKeyTap::CapsLock)),
                "HyperKeyGate",
                || "caps-lock loopback requires CapsLock tap action".into(),
            ),
        }
    }

    /// Evaluates one event at monotonic timestamp `at_ns` against current `CGEventFlags`.
    pub fn decide(&mut self, event: HyperKeyEvent, flags: u64, at_ns: u64) -> HyperKeyDecision {
        let trigger_code = self.spec.trigger.keycode();
        let side_trigger = matches!(self.spec.trigger, HyperKeyTrigger::Side(_));
        match event {
            HyperKeyEvent::KeyDown {
                keycode,
                autorepeat,
            } => {
                if keycode == trigger_code && !side_trigger {
                    if autorepeat {
                        HyperKeyDecision::Drop
                    } else {
                        self.pressed(flags & !hyper_flags::FUNCTION, at_ns)
                    }
                } else if self.is_held() {
                    self.state = HyperKeyState::Held;
                    HyperKeyDecision::Flags(self.hyper(flags))
                } else {
                    HyperKeyDecision::Pass
                }
            }
            HyperKeyEvent::KeyUp { keycode } => {
                if keycode == trigger_code && !side_trigger {
                    self.released(flags & !hyper_flags::FUNCTION, at_ns)
                } else if self.is_held() {
                    HyperKeyDecision::Flags(self.hyper(flags))
                } else {
                    HyperKeyDecision::Pass
                }
            }
            HyperKeyEvent::FlagsChanged { keycode } => {
                if keycode == trigger_code && side_trigger {
                    if self.spec.trigger.is_side_down(flags) {
                        self.pressed(flags, at_ns)
                    } else {
                        self.released(flags, at_ns)
                    }
                } else if keycode == CAPS_LOCK_KEYCODE
                    && self.state == HyperKeyState::AwaitingCapsLockLoopback
                {
                    self.state = HyperKeyState::Released;
                    HyperKeyDecision::Pass
                } else if keycode == CAPS_LOCK_KEYCODE
                    && self.spec.trigger.is_caps_lock()
                    && (flags & hyper_flags::CAPS_LOCK) != 0
                {
                    HyperKeyDecision::Remap
                } else if self.is_held() {
                    HyperKeyDecision::Flags(self.hyper(flags))
                } else {
                    HyperKeyDecision::Pass
                }
            }
        }
    }

    fn pressed(&mut self, flags: u64, at_ns: u64) -> HyperKeyDecision {
        self.state = if self.spec.tap.is_some() {
            HyperKeyState::Tapping { since_ns: at_ns }
        } else {
            HyperKeyState::Held
        };
        HyperKeyDecision::Modifier(self.hyper(flags))
    }

    fn released(&mut self, flags: u64, at_ns: u64) -> HyperKeyDecision {
        let prev = self.state;
        self.state = HyperKeyState::Released;
        let clean = self.spec.trigger.stripping(flags);
        let term_ns = self.spec.tap_threshold_ms.saturating_mul(1_000_000);
        if let HyperKeyState::Tapping { since_ns } = prev
            && at_ns < since_ns.saturating_add(term_ns)
            && let Some(tap) = self.spec.tap
        {
            if matches!(tap, HyperKeyTap::CapsLock) {
                self.state = HyperKeyState::AwaitingCapsLockLoopback;
            }
            return HyperKeyDecision::Tap { flags: clean, tap };
        }
        HyperKeyDecision::Modifier(clean)
    }

    fn hyper(&self, flags: u64) -> u64 {
        let mut out = self.spec.trigger.stripping(flags) | hyper_flags::HYPER;
        if self.spec.modifiers.contains(Modifiers::SHIFT) {
            out |= hyper_flags::SHIFT;
        }
        out
    }
}

#[cfg(test)]
mod hyperkey_tests {
    use super::*;

    #[test]
    fn default_spec_uses_capslock_hyper_without_tap() {
        let spec = HyperKeySpec::default();
        assert_eq!(spec.trigger, HyperKeyTrigger::CapsLock);
        assert_eq!(spec.tap, None);
        assert_eq!(spec.modifiers, Modifiers::HYPER);
        assert_eq!(spec.tap_threshold_ms, 200);
    }

    #[test]
    fn capslock_f18_hold_injects_hyper_and_suppresses_tap_after_chord() {
        let spec = HyperKeySpec {
            trigger: HyperKeyTrigger::CapsLock,
            tap: Some(HyperKeyTap::Key(KeyName::parse("escape").expect("esc"))),
            modifiers: Modifiers::HYPER,
            tap_threshold_ms: 200,
        };
        let mut gate = HyperKeyGate::new(spec);

        let d1 = gate.decide(
            HyperKeyEvent::KeyDown {
                keycode: F18_KEYCODE,
                autorepeat: false,
            },
            hyper_flags::FUNCTION,
            10_000_000,
        );
        assert_eq!(d1, HyperKeyDecision::Modifier(hyper_flags::HYPER));

        let rep = gate.decide(
            HyperKeyEvent::KeyDown {
                keycode: F18_KEYCODE,
                autorepeat: true,
            },
            hyper_flags::FUNCTION,
            20_000_000,
        );
        assert_eq!(rep, HyperKeyDecision::Drop);

        let chord = gate.decide(
            HyperKeyEvent::KeyDown {
                keycode: KeyName::parse("m").expect("m").keycode(),
                autorepeat: false,
            },
            0,
            50_000_000,
        );
        assert_eq!(chord, HyperKeyDecision::Flags(hyper_flags::HYPER));

        let up = gate.decide(
            HyperKeyEvent::KeyUp {
                keycode: F18_KEYCODE,
            },
            hyper_flags::FUNCTION,
            80_000_000,
        );
        assert_eq!(up, HyperKeyDecision::Modifier(0));
        assert!(!gate.is_held());
    }

    #[test]
    fn capslock_clean_tap_emits_tap_within_threshold_and_respects_timeout() {
        let esc = HyperKeyTap::Key(KeyName::parse("escape").expect("esc"));
        let mut gate = HyperKeyGate::new(HyperKeySpec {
            trigger: HyperKeyTrigger::CapsLock,
            tap: Some(esc),
            modifiers: Modifiers::HYPER.union(Modifiers::SHIFT),
            tap_threshold_ms: 200,
        });

        let down = gate.decide(
            HyperKeyEvent::KeyDown {
                keycode: F18_KEYCODE,
                autorepeat: false,
            },
            0,
            1_000_000,
        );
        assert_eq!(
            down,
            HyperKeyDecision::Modifier(hyper_flags::HYPER | hyper_flags::SHIFT)
        );
        let fast_up = gate.decide(
            HyperKeyEvent::KeyUp {
                keycode: F18_KEYCODE,
            },
            0,
            100_000_000,
        );
        assert_eq!(fast_up, HyperKeyDecision::Tap { flags: 0, tap: esc });

        let _ = gate.decide(
            HyperKeyEvent::KeyDown {
                keycode: F18_KEYCODE,
                autorepeat: false,
            },
            0,
            500_000_000,
        );
        let slow_up = gate.decide(
            HyperKeyEvent::KeyUp {
                keycode: F18_KEYCODE,
            },
            0,
            800_000_000,
        );
        assert_eq!(slow_up, HyperKeyDecision::Modifier(0));
    }

    #[test]
    fn unmapped_capslock_requests_remap_except_own_tap_toggle() {
        let mut gate = HyperKeyGate::new(HyperKeySpec {
            trigger: HyperKeyTrigger::CapsLock,
            tap: Some(HyperKeyTap::CapsLock),
            modifiers: Modifiers::HYPER,
            tap_threshold_ms: 200,
        });

        assert_eq!(
            gate.decide(
                HyperKeyEvent::FlagsChanged {
                    keycode: CAPS_LOCK_KEYCODE
                },
                hyper_flags::CAPS_LOCK,
                10,
            ),
            HyperKeyDecision::Remap
        );

        let _ = gate.decide(
            HyperKeyEvent::KeyDown {
                keycode: F18_KEYCODE,
                autorepeat: false,
            },
            0,
            1_000_000,
        );
        assert_eq!(
            gate.decide(
                HyperKeyEvent::KeyUp {
                    keycode: F18_KEYCODE
                },
                0,
                50_000_000,
            ),
            HyperKeyDecision::Tap {
                flags: 0,
                tap: HyperKeyTap::CapsLock
            }
        );
        // Synthetic Caps Lock toggle loopback passes cleanly once.
        assert_eq!(
            gate.decide(
                HyperKeyEvent::FlagsChanged {
                    keycode: CAPS_LOCK_KEYCODE
                },
                hyper_flags::CAPS_LOCK,
                60_000_000,
            ),
            HyperKeyDecision::Pass
        );
    }

    #[test]
    fn modifier_side_trigger_strips_own_side_while_preserving_other_side() {
        let trig = HyperKeyTrigger::parse("rightCommand").expect("rightCommand");
        let mut gate = HyperKeyGate::new(HyperKeySpec {
            trigger: trig,
            tap: None,
            modifiers: Modifiers::HYPER,
            tap_threshold_ms: 200,
        });
        let (own, other, logical) = ModifierSide::RightCommand.flag_bits();

        // Right Command down alone: strips own & logical, injects HYPER.
        let down = gate.decide(
            HyperKeyEvent::FlagsChanged {
                keycode: trig.keycode(),
            },
            own | logical,
            1_000_000,
        );
        assert_eq!(down, HyperKeyDecision::Modifier(hyper_flags::HYPER));

        // Release while Left Command is also held: preserves Left Command + logical mask.
        let up = gate.decide(
            HyperKeyEvent::FlagsChanged {
                keycode: trig.keycode(),
            },
            other | logical,
            50_000_000,
        );
        assert_eq!(up, HyperKeyDecision::Modifier(other | logical));
        assert!(!gate.is_held());
    }

    #[test]
    fn keyboard_mapping_claim_and_restore_preserves_unrelated_mappings() {
        let other = HyperKeyMapping {
            source: 0x7_0000_0029,
            destination: 0x7_0000_0035,
        };
        let prior_caps = HyperKeyMapping {
            source: HID_USAGE_CAPS_LOCK,
            destination: 0x7_0000_0029,
        };
        let (claimed, replaced) =
            HyperKeyMapping::claim_caps_lock(&[other, prior_caps]).expect("should claim");
        assert_eq!(claimed, vec![other, HyperKeyMapping::CAPS_LOCK_TO_F18]);
        assert_eq!(replaced, vec![prior_caps]);

        // Re-claiming an already-claimed keyboard is a no-op.
        assert!(HyperKeyMapping::claim_caps_lock(&claimed).is_none());

        // Restoring puts back prior_caps and preserves `other`.
        let restored =
            HyperKeyMapping::restore_caps_lock(&claimed, &replaced).expect("should restore");
        assert_eq!(restored, vec![other, prior_caps]);

        // If another app changed Caps Lock in the meantime, restore leaves it untouched.
        assert!(HyperKeyMapping::restore_caps_lock(&[other, prior_caps], &replaced).is_none());
    }
}
