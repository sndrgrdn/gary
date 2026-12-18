//! Process exit codes shared by `gary` CLI, app daemon, and supervisor.

/// Standard and Gary-specific process exit codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(i32)]
pub enum ProcessExit {
    Ok = 0,
    Error = 1,
    Usage = 64,
    NoInput = 66,
    AlreadyRunning = 75,
    Restart = 76,
}

impl ProcessExit {
    #[must_use]
    pub const fn code(self) -> i32 {
        self as i32
    }

    #[must_use]
    pub const fn from_code(code: i32) -> Option<Self> {
        match code {
            0 => Some(Self::Ok),
            1 => Some(Self::Error),
            64 => Some(Self::Usage),
            66 => Some(Self::NoInput),
            75 => Some(Self::AlreadyRunning),
            76 => Some(Self::Restart),
            _ => None,
        }
    }
}
