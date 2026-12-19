//! Monotonic tokens, VM handles, request IDs, and timer commands.

use std::fmt;
use std::num::NonZeroU64;
use std::time::Duration;

use gary_types::{DisplayId, SlotKey, SurfaceName};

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
    next: Option<NonZeroU64>,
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
            next: NonZeroU64::new(1),
        }
    }

    /// Issues the next unique token, or `None` once the token space is exhausted.
    #[must_use]
    pub fn issue(&mut self) -> Option<Token> {
        let current = self.next?;
        self.next = current.checked_add(1);
        Some(Token(current))
    }

    /// Issues the next unique VM ID, or `None` once the token space is exhausted.
    #[must_use]
    pub fn issue_vm(&mut self) -> Option<VmId> {
        self.issue().map(|token| VmId(token.0))
    }

    /// Issues the next unique request ID, or `None` once the token space is exhausted.
    #[must_use]
    pub fn issue_request(&mut self) -> Option<RequestId> {
        self.issue().map(|token| RequestId(token.0))
    }
}

/// Identifies which machine owns an armed timer.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TimerKind {
    PluginRestart(SlotKey),
    SurfacePark {
        slot: SlotKey,
        surface: SurfaceName,
        display: DisplayId,
    },
    WallpaperResample(DisplayId),
    ReplayStep,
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
