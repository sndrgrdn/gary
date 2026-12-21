//! Pure delegate lifecycle state machine for asynchronous Bluetooth operations.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PendingPhase {
    Active,
    TimedOutAwaitingLateCallback,
    Completed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PendingEvent {
    DeadlineExpired,
    CallbackArrived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PendingEffect {
    None,
    CancelAndReplyTimeout,
    CompleteReply,
    ReleaseLateDelegate,
}

pub(super) const fn advance_phase(
    phase: PendingPhase,
    event: PendingEvent,
) -> (PendingPhase, PendingEffect) {
    match (phase, event) {
        (PendingPhase::Active, PendingEvent::DeadlineExpired) => (
            PendingPhase::TimedOutAwaitingLateCallback,
            PendingEffect::CancelAndReplyTimeout,
        ),
        (PendingPhase::Active, PendingEvent::CallbackArrived) => {
            (PendingPhase::Completed, PendingEffect::CompleteReply)
        }
        (PendingPhase::TimedOutAwaitingLateCallback, PendingEvent::CallbackArrived) => {
            (PendingPhase::Completed, PendingEffect::ReleaseLateDelegate)
        }
        (phase, PendingEvent::DeadlineExpired) => (phase, PendingEffect::None),
        (phase, PendingEvent::CallbackArrived) => (phase, PendingEffect::None),
    }
}
