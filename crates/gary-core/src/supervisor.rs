//! M11 `Supervisor`: crash supervision loop for `gary app` with `RestartBudget` and exit-code rules.

use std::time::Duration;

use gary_protocol::ProcessExit;
use gary_types::{Instant, InvariantViolation, RestartBudget, RestartOutcome, ensure};

const CRASH_PAUSE: Duration = Duration::from_secs(1);

/// Explicit state of the process supervisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupervisorState {
    Stopped,
    Running,
    PausedForRestart,
    Terminated(ProcessExit),
}

/// Action returned by [`Supervisor`] to the binary entrypoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupervisorAction {
    SpawnChild,
    WaitAndSpawn(Duration),
    RestoreDesktopAndExit(ProcessExit),
    Exit(ProcessExit),
    NoOp,
}

/// M11: Decides whether to respawn `gary app` or restore desktop state and exit.
///
/// `SupervisorState::Terminated(_)` is strictly absorbing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Supervisor {
    state: SupervisorState,
    budget: RestartBudget,
}

impl Default for Supervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl Supervisor {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: SupervisorState::Stopped,
            budget: RestartBudget::default_budget(),
        }
    }

    /// Starts the first supervised child (only valid from `Stopped`).
    #[must_use]
    pub fn start(&mut self) -> SupervisorAction {
        match self.state {
            SupervisorState::Stopped => {
                self.state = SupervisorState::Running;
                SupervisorAction::SpawnChild
            }
            SupervisorState::Running | SupervisorState::PausedForRestart => SupervisorAction::NoOp,
            SupervisorState::Terminated(exit) => SupervisorAction::Exit(exit),
        }
    }

    /// Handles child process exit code (only valid while `Running`; `Terminated` is absorbing).
    #[must_use]
    pub fn on_child_exit(&mut self, code: i32, now: Instant) -> SupervisorAction {
        match self.state {
            SupervisorState::Stopped | SupervisorState::PausedForRestart => {
                return SupervisorAction::NoOp;
            }
            SupervisorState::Terminated(exit) => return SupervisorAction::Exit(exit),
            SupervisorState::Running => {}
        }
        match ProcessExit::from_code(code) {
            Some(ProcessExit::Ok) => {
                self.state = SupervisorState::Terminated(ProcessExit::Ok);
                SupervisorAction::Exit(ProcessExit::Ok)
            }
            Some(ProcessExit::AlreadyRunning) => {
                self.state = SupervisorState::Terminated(ProcessExit::AlreadyRunning);
                SupervisorAction::Exit(ProcessExit::AlreadyRunning)
            }
            Some(ProcessExit::Restart) => {
                self.state = SupervisorState::Running;
                SupervisorAction::SpawnChild
            }
            Some(ProcessExit::Error | ProcessExit::Usage | ProcessExit::NoInput) | None => {
                match self.budget.record(now) {
                    RestartOutcome::Allow { .. } => {
                        self.state = SupervisorState::PausedForRestart;
                        SupervisorAction::WaitAndSpawn(CRASH_PAUSE)
                    }
                    RestartOutcome::Exhausted { .. } => {
                        self.state = SupervisorState::Terminated(ProcessExit::Error);
                        SupervisorAction::RestoreDesktopAndExit(ProcessExit::Error)
                    }
                }
            }
        }
    }

    /// Marks the pause complete and transitions back to `Running`.
    #[must_use]
    pub fn on_pause_elapsed(&mut self) -> Option<SupervisorAction> {
        if self.state == SupervisorState::PausedForRestart {
            self.state = SupervisorState::Running;
            Some(SupervisorAction::SpawnChild)
        } else {
            None
        }
    }

    #[must_use]
    pub const fn state(&self) -> SupervisorState {
        self.state
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.budget.check_invariants()?;
        ensure(
            !matches!(
                self.state,
                SupervisorState::Terminated(ProcessExit::Restart)
            ),
            "Supervisor",
            || "terminated with Restart code".into(),
        )
    }
}
