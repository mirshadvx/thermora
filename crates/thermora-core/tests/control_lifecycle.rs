use std::{
    mem,
    path::PathBuf,
    time::{Duration, UNIX_EPOCH},
};

use thermora_core::{
    BackendStatus, ControlError, CoolingController, CoolingPreset, CoolingProfile, CoolingRequest,
    FanLimits, FanTarget, MetricId, MetricKind, MetricReading, RecoveryAction, RecoveryState,
    SensorThermalLimits, SensorValue, SessionConfig, SessionOutcome, SessionStopReason,
    SimulatedControlSession, SimulatedController, TelemetryFrame, TelemetrySource,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum InjectedFault {
    #[default]
    None,

    RejectBeforeApply,
    ApplyThenError,
    AcknowledgeWithoutApply,
}

struct SimulatedPlant {
    controller: SimulatedController,
    observed_state: CoolingRequest,
    commands: Vec<CoolingRequest>,

    next_override_fault: InjectedFault,
    next_automatic_fault: InjectedFault,

    verification_unavailable: bool,
}

impl SimulatedPlant {
    fn new() -> Self {
        let controller = SimulatedController::new(vec![
            FanLimits {
                channel: 1,
                minimum_rpm: 1000,
                maximum_rpm: 4000,
                step_rpm: 100,
            },
            FanLimits {
                channel: 2,
                minimum_rpm: 1200,
                maximum_rpm: 3600,
                step_rpm: 100,
            },
        ])
        .unwrap();

        Self {
            controller,
            observed_state: CoolingRequest::Automatic,
            commands: Vec::new(),

            next_override_fault: InjectedFault::None,
            next_automatic_fault: InjectedFault::None,

            verification_unavailable: false,
        }
    }

    fn submit(&mut self, request: CoolingRequest) -> Result<(), ControlError> {
        let fault = if matches!(&request, CoolingRequest::Automatic) {
            mem::take(&mut self.next_automatic_fault)
        } else {
            mem::take(&mut self.next_override_fault)
        };

        self.commands.push(request.clone());

        if fault == InjectedFault::RejectBeforeApply {
            return Err(ControlError::BackendFailure(String::from(
                "Injected rejection",
            )));
        }

        self.controller.submit(request.clone())?;

        if fault != InjectedFault::AcknowledgeWithoutApply {
            self.observed_state = request;
        }

        if fault == InjectedFault::ApplyThenError {
            return Err(ControlError::BackendFailure(String::from(
                "Injected failure after state change",
            )));
        }

        Ok(())
    }

    fn verify_automatic(&self) -> bool {
        !self.verification_unavailable && matches!(&self.observed_state, CoolingRequest::Automatic)
    }
}

fn simulated_request(demand_percent: u8) -> CoolingRequest {
    let demand = u32::from(demand_percent);

    let fan1_rpm = (10 + (30 * demand).div_ceil(100)) * 100;

    let fan2_rpm = (12 + (24 * demand).div_ceil(100)) * 100;

    CoolingRequest::Manual(vec![
        FanTarget {
            channel: 1,
            rpm: fan1_rpm,
        },
        FanTarget {
            channel: 2,
            rpm: fan2_rpm,
        },
    ])
}

fn cpu_id() -> MetricId {
    MetricId::Hwmon {
        location: PathBuf::from("/simulated/cpu"),
        driver: String::from("k10temp"),
        kind: MetricKind::Temperature,
        channel: 1,
    }
}

fn gpu_id() -> MetricId {
    MetricId::Nvidia {
        uuid: String::from("simulated-gpu"),
        kind: MetricKind::Temperature,
    }
}

fn session() -> SimulatedControlSession {
    let profile =
        CoolingProfile::simulated_preset(CoolingPreset::Balanced, cpu_id(), gpu_id()).unwrap();

    let limits = vec![
        SensorThermalLimits {
            metric_id: cpu_id(),
            minimum_mc: 0,
            maximum_mc: 100_000,
            critical_mc: 75_000,
        },
        SensorThermalLimits {
            metric_id: gpu_id(),
            minimum_mc: 0,
            maximum_mc: 100_000,
            critical_mc: 70_000,
        },
    ];

    let config = SessionConfig {
        lease: Duration::from_secs(10),
        max_frame_age: Duration::from_secs(2),
        max_collection_duration: Duration::from_millis(500),
    };

    SimulatedControlSession::new(profile, limits, config).unwrap()
}

fn temperature_reading(id: MetricId, temperature: f64) -> MetricReading {
    let source = match &id {
        MetricId::Hwmon { .. } => TelemetrySource::Hwmon,
        MetricId::Nvidia { .. } => TelemetrySource::Nvidia,
    };

    MetricReading {
        id: Some(id),
        source,
        device_name: String::from("Simulated device"),
        label: String::from("Temperature"),
        kind: MetricKind::Temperature,
        value: Ok(SensorValue::TemperatureCelsius(temperature)),
    }
}

fn frame(seconds: u64, cpu: f64, gpu: Option<f64>) -> TelemetryFrame {
    let mut metrics = vec![temperature_reading(cpu_id(), cpu)];

    if let Some(temperature) = gpu {
        metrics.push(temperature_reading(gpu_id(), temperature));
    }

    TelemetryFrame {
        sampled_at: UNIX_EPOCH + Duration::from_secs(100 + seconds),

        collection_duration: Duration::from_millis(100),

        hwmon_status: BackendStatus::Ready,
        nvidia_status: BackendStatus::Ready,

        metrics,
        warnings: Vec::new(),
    }
}

fn drive_recovery(
    session: &mut SimulatedControlSession,
    plant: &mut SimulatedPlant,
    outcome: &SessionOutcome,
) {
    if matches!(
        outcome,
        SessionOutcome::Stopped {
            action: RecoveryAction::RequestAutomatic,
            ..
        }
    ) {
        let accepted = plant.submit(CoolingRequest::Automatic).is_ok();

        let action = session.acknowledge_automatic(accepted).unwrap();

        if matches!(action, RecoveryAction::VerifyRecovery) {
            session.verify_recovery(plant.verify_automatic()).unwrap();
        }
    }
}

fn tick(
    session: &mut SimulatedControlSession,
    plant: &mut SimulatedPlant,
    seconds: u64,
    cpu: f64,
    gpu: Option<f64>,
) -> SessionOutcome {
    let telemetry = frame(seconds, cpu, gpu);

    let outcome = session
        .process(
            &telemetry,
            telemetry.sampled_at + Duration::from_millis(100),
            Duration::from_secs(seconds),
        )
        .unwrap();

    let outcome = match &outcome {
        SessionOutcome::Demand { output_percent, .. } => {
            let request = simulated_request(*output_percent);

            let result = plant.submit(request);

            session
                .acknowledge_command(result)
                .unwrap()
                .unwrap_or(outcome)
        }

        _ => outcome,
    };

    drive_recovery(session, plant, &outcome);

    outcome
}

#[test]
fn applies_valid_managed_request() {
    let mut session = session();
    let mut plant = SimulatedPlant::new();

    tick(&mut session, &mut plant, 0, 60.0, Some(60.0));

    assert_eq!(plant.observed_state, simulated_request(65));

    assert!(matches!(
        session.recovery().state(),
        RecoveryState::OverrideActive
    ));
}

#[test]
fn applies_emergency_cooling_request() {
    let mut session = session();
    let mut plant = SimulatedPlant::new();

    tick(&mut session, &mut plant, 0, 50.0, Some(50.0));

    tick(&mut session, &mut plant, 1, 75.0, Some(50.0));

    assert_eq!(plant.observed_state, simulated_request(100));
}

#[test]
fn recovers_after_initial_command_rejection() {
    let mut session = session();
    let mut plant = SimulatedPlant::new();

    plant.next_override_fault = InjectedFault::RejectBeforeApply;

    let outcome = tick(&mut session, &mut plant, 0, 50.0, Some(50.0));

    assert!(matches!(
        outcome,
        SessionOutcome::Stopped {
            reason: SessionStopReason::CommandFailed(_),
            ..
        }
    ));

    assert!(matches!(
        session.recovery().state(),
        RecoveryState::RecoveredLocked
    ));

    assert_eq!(plant.commands.len(), 2);
}

#[test]
fn recovers_when_command_changes_state_then_fails() {
    let mut session = session();
    let mut plant = SimulatedPlant::new();

    plant.next_override_fault = InjectedFault::ApplyThenError;

    tick(&mut session, &mut plant, 0, 50.0, Some(50.0));

    assert_eq!(plant.observed_state, CoolingRequest::Automatic);

    assert!(matches!(
        session.recovery().state(),
        RecoveryState::RecoveredLocked
    ));
}

#[test]
fn recovers_after_active_control_update_fails() {
    let mut session = session();
    let mut plant = SimulatedPlant::new();

    tick(&mut session, &mut plant, 0, 50.0, Some(50.0));

    plant.next_override_fault = InjectedFault::RejectBeforeApply;

    tick(&mut session, &mut plant, 1, 60.0, Some(60.0));

    assert!(session.is_locked());

    assert_eq!(plant.observed_state, CoolingRequest::Automatic);
}

#[test]
fn locks_when_automatic_recovery_is_rejected() {
    let mut session = session();
    let mut plant = SimulatedPlant::new();

    tick(&mut session, &mut plant, 0, 50.0, Some(50.0));

    plant.next_automatic_fault = InjectedFault::RejectBeforeApply;

    tick(&mut session, &mut plant, 1, 50.0, None);

    assert!(matches!(
        session.recovery().state(),
        RecoveryState::UnconfirmedLocked
    ));

    assert!(!plant.verify_automatic());
}

#[test]
fn detects_automatic_acknowledgment_without_state_change() {
    let mut session = session();
    let mut plant = SimulatedPlant::new();

    tick(&mut session, &mut plant, 0, 50.0, Some(50.0));

    plant.next_automatic_fault = InjectedFault::AcknowledgeWithoutApply;

    tick(&mut session, &mut plant, 1, 50.0, None);

    assert_eq!(
        plant.controller.requested_state(),
        &CoolingRequest::Automatic
    );

    assert_ne!(plant.observed_state, CoolingRequest::Automatic);

    assert!(matches!(
        session.recovery().state(),
        RecoveryState::UnconfirmedLocked
    ));
}

#[test]
fn locks_when_recovery_verification_is_unavailable() {
    let mut session = session();
    let mut plant = SimulatedPlant::new();

    tick(&mut session, &mut plant, 0, 50.0, Some(50.0));

    plant.verification_unavailable = true;

    tick(&mut session, &mut plant, 1, 50.0, None);

    assert!(matches!(
        session.recovery().state(),
        RecoveryState::UnconfirmedLocked
    ));
}

#[test]
fn never_issues_new_managed_commands_after_locking() {
    let mut session = session();
    let mut plant = SimulatedPlant::new();

    tick(&mut session, &mut plant, 0, 50.0, Some(50.0));

    tick(&mut session, &mut plant, 1, 50.0, None);

    let previous_commands = plant.commands.len();

    let outcome = tick(&mut session, &mut plant, 2, 60.0, Some(60.0));

    assert!(matches!(outcome, SessionOutcome::Locked));

    assert_eq!(plant.commands.len(), previous_commands);
}

#[test]
fn rejects_processing_while_command_is_unacknowledged() {
    let mut session = session();

    let first = frame(0, 50.0, Some(50.0));

    session
        .process(
            &first,
            first.sampled_at + Duration::from_millis(100),
            Duration::ZERO,
        )
        .unwrap();

    let second = frame(1, 60.0, Some(60.0));

    let outcome = session
        .process(
            &second,
            second.sampled_at + Duration::from_millis(100),
            Duration::from_secs(1),
        )
        .unwrap();

    assert!(matches!(
        outcome,
        SessionOutcome::Stopped {
            reason: SessionStopReason::CommandUnacknowledged,
            action: RecoveryAction::RequestAutomatic,
        }
    ));
}

#[test]
fn invalid_initial_telemetry_issues_no_commands() {
    let mut session = session();
    let mut plant = SimulatedPlant::new();

    tick(&mut session, &mut plant, 0, 50.0, None);

    assert!(session.is_locked());

    assert!(plant.commands.is_empty());
}

#[test]
fn restores_automatic_after_lease_expiration() {
    let mut session = session();
    let mut plant = SimulatedPlant::new();

    tick(&mut session, &mut plant, 0, 50.0, Some(50.0));

    let outcome = session.poll(Duration::from_secs(10)).unwrap().unwrap();

    drive_recovery(&mut session, &mut plant, &outcome);

    assert!(matches!(
        session.recovery().state(),
        RecoveryState::RecoveredLocked
    ));

    assert_eq!(plant.observed_state, CoolingRequest::Automatic);
}
