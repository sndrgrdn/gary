//! Monotonic [`RequestId`] allocator shared by stateful built-in plugins.

use gary_plugin_sdk::{InvariantViolation, RequestId};

/// Monotonic allocator yielding non-zero [`RequestId`] values starting at `1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestSeq {
    next: u64,
}

impl Default for RequestSeq {
    fn default() -> Self {
        Self { next: 1 }
    }
}

impl RequestSeq {
    /// Returns the next [`RequestId`] to be allocated.
    #[must_use]
    pub const fn next_req(self) -> RequestId {
        RequestId(self.next)
    }

    /// Allocates the next [`RequestId`], returning `None` if exhausted.
    #[must_use]
    pub const fn alloc(&mut self) -> Option<RequestId> {
        let Some(next) = self.next.checked_add(1) else {
            return None;
        };
        let id = RequestId(self.next);
        self.next = next;
        Some(id)
    }

    /// Verifies that `id` was previously allocated by this sequence (`1..self.next`).
    pub fn check_in_range(
        self,
        owner: &'static str,
        label: &str,
        id: RequestId,
    ) -> Result<(), InvariantViolation> {
        if id.0 == 0 || id.0 >= self.next {
            return Err(InvariantViolation::new(
                owner,
                format!("{label} RequestId {} outside 1..{}", id.0, self.next),
            ));
        }
        Ok(())
    }
}
