//! Structured invariant violations checked by state machines and Hegel properties.

use std::error::Error;
use std::fmt;

/// First invariant rule broken by a stateful type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvariantViolation {
    pub subject: &'static str,
    pub message: String,
}

impl InvariantViolation {
    /// Creates a new violation naming the owning type and failed rule.
    #[must_use]
    pub fn new(subject: &'static str, message: impl Into<String>) -> Self {
        Self {
            subject,
            message: message.into(),
        }
    }
}

impl fmt::Display for InvariantViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} invariant violated: {}", self.subject, self.message)
    }
}

impl Error for InvariantViolation {}

/// Returns `Ok(())` when `holds` is true, or an [`InvariantViolation`] built lazily.
pub fn ensure(
    holds: bool,
    subject: &'static str,
    message: impl FnOnce() -> String,
) -> Result<(), InvariantViolation> {
    if holds {
        Ok(())
    } else {
        Err(InvariantViolation::new(subject, message()))
    }
}

#[macro_export]
#[doc(hidden)]
macro_rules! chk {
    ($cond:expr, $sub:expr, $($arg:tt)+) => {
        if !$cond {
            return Err($crate::invariant::InvariantViolation::new($sub, format!($($arg)+)));
        }
    };
}
