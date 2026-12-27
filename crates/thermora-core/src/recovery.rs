#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RecoveryState {
    #[default]
    MonitoringOnly,

    ApplyingOverride,
    OverrideActive,
    RecoveryPending,
    VerifyingRecovery,
    RecoveredLocked,
    UnconfirmedLocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryEvent {
    StartOverride,
    OverrideAccepted,
    OverrideFailed,

    TelemetryLost,
    LeaseExpired,
    StopRequested,

    AutomaticAccepted,
    AutomaticFailed,

    RecoveryVerified,
    RecoveryUnverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryAction {
    None,
    SubmitOverride,
    RequestAutomatic,
    VerifyRecovery,
    LockSession,
}

#[derive(Debug, PartialEq, Eq)]
pub struct TransitionError {
    pub state: RecoveryState,
    pub event: RecoveryEvent,
}

#[derive(Debug, Default)]
pub struct RecoveryMachine {
    state: RecoveryState,
}

impl RecoveryMachine {
    pub fn state(&self) -> RecoveryState {
        self.state
    }

    pub fn apply(&mut self, event: RecoveryEvent) -> Result<RecoveryAction, TransitionError> {
        use RecoveryAction::{LockSession, None, RequestAutomatic, SubmitOverride, VerifyRecovery};
        use RecoveryEvent::*;
        use RecoveryState::*;

        let (next, action) = match (self.state, event) {
            (MonitoringOnly, StartOverride) => (ApplyingOverride, SubmitOverride),

            (ApplyingOverride, OverrideAccepted) => (OverrideActive, None),
            (ApplyingOverride, OverrideFailed) => (RecoveryPending, RequestAutomatic),

            (ApplyingOverride | OverrideActive, TelemetryLost | LeaseExpired | StopRequested) => {
                (RecoveryPending, RequestAutomatic)
            }

            (RecoveryPending, TelemetryLost | LeaseExpired | StopRequested) => {
                (RecoveryPending, None)
            }

            (RecoveryPending, AutomaticAccepted) => (VerifyingRecovery, VerifyRecovery),
            (RecoveryPending, AutomaticFailed) => (UnconfirmedLocked, LockSession),

            (VerifyingRecovery, RecoveryVerified) => (RecoveredLocked, None),
            (VerifyingRecovery, RecoveryUnverified) => (UnconfirmedLocked, LockSession),

            (state, event) => {
                return Err(TransitionError { state, event });
            }
        };

        self.state = next;

        Ok(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active_machine() -> RecoveryMachine {
        let mut machine = RecoveryMachine::default();

        machine.apply(RecoveryEvent::StartOverride).unwrap();

        machine.apply(RecoveryEvent::OverrideAccepted).unwrap();

        machine
    }

    #[test]
    fn begins_in_monitoring_mode() {
        let machine = RecoveryMachine::default();

        assert_eq!(machine.state(), RecoveryState::MonitoringOnly);
    }

    #[test]
    fn recovers_after_failed_override() {
        let mut machine = RecoveryMachine::default();

        machine.apply(RecoveryEvent::StartOverride).unwrap();

        let action = machine.apply(RecoveryEvent::OverrideFailed).unwrap();

        assert_eq!(action, RecoveryAction::RequestAutomatic);

        assert_eq!(machine.state(), RecoveryState::RecoveryPending);
    }

    #[test]
    fn requests_recovery_when_telemetry_is_lost() {
        let mut machine = active_machine();

        assert_eq!(
            machine.apply(RecoveryEvent::TelemetryLost),
            Ok(RecoveryAction::RequestAutomatic)
        );

        assert_eq!(machine.state(), RecoveryState::RecoveryPending);
    }

    #[test]
    fn requests_recovery_when_lease_expires() {
        let mut machine = active_machine();

        assert_eq!(
            machine.apply(RecoveryEvent::LeaseExpired),
            Ok(RecoveryAction::RequestAutomatic)
        );
    }

    #[test]
    fn requires_separate_recovery_verification() {
        let mut machine = active_machine();

        machine.apply(RecoveryEvent::StopRequested).unwrap();

        let action = machine.apply(RecoveryEvent::AutomaticAccepted).unwrap();

        assert_eq!(action, RecoveryAction::VerifyRecovery);

        assert_eq!(machine.state(), RecoveryState::VerifyingRecovery);

        machine.apply(RecoveryEvent::RecoveryVerified).unwrap();

        assert_eq!(machine.state(), RecoveryState::RecoveredLocked);
    }

    #[test]
    fn locks_after_failed_automatic_request() {
        let mut machine = active_machine();

        machine.apply(RecoveryEvent::StopRequested).unwrap();

        machine.apply(RecoveryEvent::AutomaticFailed).unwrap();

        assert_eq!(machine.state(), RecoveryState::UnconfirmedLocked);
    }

    #[test]
    fn locks_after_failed_verification() {
        let mut machine = active_machine();

        machine.apply(RecoveryEvent::StopRequested).unwrap();

        machine.apply(RecoveryEvent::AutomaticAccepted).unwrap();

        machine.apply(RecoveryEvent::RecoveryUnverified).unwrap();

        assert_eq!(machine.state(), RecoveryState::UnconfirmedLocked);
    }

    #[test]
    fn prevents_restart_after_recovery_failure() {
        let mut machine = active_machine();

        machine.apply(RecoveryEvent::StopRequested).unwrap();

        machine.apply(RecoveryEvent::AutomaticFailed).unwrap();

        assert!(machine.apply(RecoveryEvent::StartOverride).is_err());

        assert_eq!(machine.state(), RecoveryState::UnconfirmedLocked);
    }

    #[test]
    fn ignores_repeated_recovery_triggers() {
        let mut machine = active_machine();

        machine.apply(RecoveryEvent::TelemetryLost).unwrap();

        assert_eq!(
            machine.apply(RecoveryEvent::LeaseExpired),
            Ok(RecoveryAction::None)
        );

        assert_eq!(machine.state(), RecoveryState::RecoveryPending);
    }
}
