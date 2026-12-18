//! Monotonic tokens, VM handles, request IDs, and timer commands.

use std::fmt;
use std::num::NonZeroU64;
use std::time::Duration;

use gary_types::{DisplayId, InvariantViolation, SlotKey, SurfaceName, ensure};

macro_rules! seq_id {
    ($name:ident, $prefix:literal) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(NonZeroU64);

        impl $name {
            #[must_use]
            pub const fn get(self) -> u64 {
                self.0.get()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($prefix, "{}"), self.0)
            }
        }
    };
}

seq_id!(Token, "#");
seq_id!(VmId, "vm#");
seq_id!(RequestId, "req#");

/// Deterministic monotonic token generator owned by `Shell`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tokens {
    next: NonZeroU64,
}

impl Default for Tokens {
    fn default() -> Self {
        Self::new()
    }
}

impl Tokens {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            next: NonZeroU64::MIN,
        }
    }

    #[must_use]
    pub fn issue(&mut self) -> Token {
        let token = Token(self.next);
        self.next = self.next.checked_add(1).unwrap_or(NonZeroU64::MAX);
        token
    }

    #[must_use]
    pub fn issue_vm(&mut self) -> VmId {
        VmId(self.issue().0)
    }

    #[must_use]
    pub fn issue_request(&mut self) -> RequestId {
        RequestId(self.issue().0)
    }

    #[must_use]
    pub fn issued(&self, token: Token) -> bool {
        token.0 < self.next || self.next == NonZeroU64::MAX
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(self.next.get() >= 1, "Tokens", || {
            "next token is zero".into()
        })
    }
}

/// Identifies which machine owns an armed timer.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TimerKind {
    PluginRestart(SlotKey),
    PluginIdle(SlotKey),
    SurfacePark {
        slot: SlotKey,
        surface: SurfaceName,
        display: DisplayId,
    },
    BarContrastResample(DisplayId),
    MenuBarRevealPoll,
    DockReapply,
    ConfigDebounce,
    OnboardingPoll,
    DragTileTimeout,
    TraceIdle,
    SupervisorPause,
}

/// Concrete armed timer instance carrying a unique monotonic token.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimerId {
    pub kind: TimerKind,
    pub token: Token,
}

/// Pure timer command emitted as an [`Effect`](crate::Effect).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimerCommand {
    Arm { id: TimerId, after: Duration },
    Cancel(TimerId),
}
