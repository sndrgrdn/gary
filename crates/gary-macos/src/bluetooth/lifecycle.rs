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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_retains_delegate_until_late_callback_releases_it() {
        let (phase, effect) = advance_phase(PendingPhase::Active, PendingEvent::DeadlineExpired);
        assert_eq!(phase, PendingPhase::TimedOutAwaitingLateCallback);
        assert_eq!(effect, PendingEffect::CancelAndReplyTimeout);
        assert_ne!(phase, PendingPhase::Completed);

        let (phase, effect) = advance_phase(phase, PendingEvent::DeadlineExpired);
        assert_eq!(phase, PendingPhase::TimedOutAwaitingLateCallback);
        assert_eq!(effect, PendingEffect::None);

        let (phase, effect) = advance_phase(phase, PendingEvent::CallbackArrived);
        assert_eq!(phase, PendingPhase::Completed);
        assert_eq!(effect, PendingEffect::ReleaseLateDelegate);
    }

    #[test]
    fn normal_callback_completes_reply_before_releasing_delegate() {
        let (phase, effect) = advance_phase(PendingPhase::Active, PendingEvent::CallbackArrived);
        assert_eq!(phase, PendingPhase::Completed);
        assert_eq!(effect, PendingEffect::CompleteReply);
        let (phase, effect) = advance_phase(phase, PendingEvent::DeadlineExpired);
        assert_eq!(phase, PendingPhase::Completed);
        assert_eq!(effect, PendingEffect::None);
    }
}
