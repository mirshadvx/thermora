use std::time::{Duration, SystemTime};

use crate::{
    control::ControlError,
    cooling_profile::{CoolingProfile, CoolingProfileKind, ProfileError},
    hysteresis::{Hysteresis, HysteresisError},
    rate_limiter::{RateLimitError, RateLimiter},
    recovery::{RecoveryAction, RecoveryEvent, RecoveryMachine, RecoveryState, TransitionError},
    telemetry::TelemetryFrame,
    thermal_safety::{
        SafetyConfigError, SafetyFault, SafetyOutcome, SensorThermalLimits, ThermalSafetyPolicy,
    },
};

#[derive(Debug, Clone, Copy)]
pub struct SessionConfig {
    pub lease: Duration,
    pub max_frame_age: Duration,
    pub max_collection_duration: Duration,
}

#[derive(Debug)]
pub enum SessionBuildError {
    AutomaticProfile,
    InvalidLease,
    Profile(ProfileError),
    Safety(SafetyConfigError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionStopReason {
    LeaseExpired,
    TelemetryGap,
    ClockOrder,
    FrameOrder,
    Safety(SafetyFault),
    Hysteresis(HysteresisError),
    RateLimiter(RateLimitError),
    StopRequested,
    CommandFailed(String),
    CommandUnacknowledged,
    UnexpectedAcknowledgment,
}

#[derive(Debug)]
pub enum SessionOutcome {
    Demand {
        profile: CoolingProfileKind,
        raw_percent: u8,
        stabilized_percent: u8,
        output_percent: u8,
        emergency: bool,
    },

    Stopped {
        reason: SessionStopReason,
        action: RecoveryAction,
    },

    Locked,
}

pub struct SimulatedControlSession {
    profile: CoolingProfileKind,
    config: SessionConfig,
    safety: ThermalSafetyPolicy,
    hysteresis: Hysteresis,
    limiter: RateLimiter,
    recovery: RecoveryMachine,

    max_observation_gap: Duration,
    last_clock: Duration,
    last_observation: Option<Duration>,
    last_frame: Option<SystemTime>,

    stopped: bool,
    pending_command: bool,
}

impl SimulatedControlSession {
    pub fn new(
        profile: CoolingProfile,
        limits: Vec<SensorThermalLimits>,
        config: SessionConfig,
    ) -> Result<Self, SessionBuildError> {
        if config.lease.is_zero() {
            return Err(SessionBuildError::InvalidLease);
        }

        let managed = profile
            .managed()
            .ok_or(SessionBuildError::AutomaticProfile)?;

        let settings = managed.transitions();

        let safety = ThermalSafetyPolicy::new(
            managed.policy().clone(),
            limits,
            config.max_frame_age,
            config.max_collection_duration,
        )
        .map_err(SessionBuildError::Safety)?;

        let (hysteresis, limiter) = settings
            .build_session()
            .map_err(SessionBuildError::Profile)?;

        Ok(Self {
            profile: profile.kind(),
            config,
            safety,
            hysteresis,
            limiter,
            recovery: RecoveryMachine::default(),

            max_observation_gap: settings.max_observation_gap(),

            last_clock: Duration::ZERO,
            last_observation: None,
            last_frame: None,

            stopped: false,
            pending_command: false,
        })
    }

    pub fn recovery(&self) -> &RecoveryMachine {
        &self.recovery
    }

    pub fn is_locked(&self) -> bool {
        self.stopped
    }
}

impl SimulatedControlSession {
    pub fn poll(&mut self, elapsed: Duration) -> Result<Option<SessionOutcome>, TransitionError> {
        if self.stopped {
            return Ok(Some(SessionOutcome::Locked));
        }

        if elapsed < self.last_clock {
            return self.finish(SessionStopReason::ClockOrder).map(Some);
        }

        self.last_clock = elapsed;

        if elapsed >= self.config.lease {
            return self.finish(SessionStopReason::LeaseExpired).map(Some);
        }

        let last = self.last_observation.unwrap_or(Duration::ZERO);

        if elapsed - last > self.max_observation_gap {
            return self.finish(SessionStopReason::TelemetryGap).map(Some);
        }

        Ok(None)
    }
}

impl SimulatedControlSession {
    fn finish(&mut self, reason: SessionStopReason) -> Result<SessionOutcome, TransitionError> {
        if self.stopped {
            return Ok(SessionOutcome::Locked);
        }

        self.stopped = true;

        self.pending_command = false;

        self.hysteresis.reset();
        self.limiter.reset();

        let event = match &reason {
            SessionStopReason::LeaseExpired => RecoveryEvent::LeaseExpired,

            SessionStopReason::StopRequested
            | SessionStopReason::CommandFailed(_)
            | SessionStopReason::CommandUnacknowledged
            | SessionStopReason::UnexpectedAcknowledgment => RecoveryEvent::StopRequested,

            _ => RecoveryEvent::TelemetryLost,
        };

        let action = if matches!(
            self.recovery.state(),
            RecoveryState::ApplyingOverride | RecoveryState::OverrideActive
        ) {
            self.recovery.apply(event)?
        } else {
            RecoveryAction::None
        };

        Ok(SessionOutcome::Stopped { reason, action })
    }

    pub fn request_stop(&mut self) -> Result<SessionOutcome, TransitionError> {
        self.finish(SessionStopReason::StopRequested)
    }

    pub fn acknowledge_automatic(
        &mut self,
        accepted: bool,
    ) -> Result<RecoveryAction, TransitionError> {
        let event = if accepted {
            RecoveryEvent::AutomaticAccepted
        } else {
            RecoveryEvent::AutomaticFailed
        };

        self.recovery.apply(event)
    }

    pub fn verify_recovery(&mut self, verified: bool) -> Result<RecoveryAction, TransitionError> {
        let event = if verified {
            RecoveryEvent::RecoveryVerified
        } else {
            RecoveryEvent::RecoveryUnverified
        };

        self.recovery.apply(event)
    }
}

impl SimulatedControlSession {
    pub fn process(
        &mut self,
        frame: &TelemetryFrame,
        now: SystemTime,
        elapsed: Duration,
    ) -> Result<SessionOutcome, TransitionError> {
        if let Some(outcome) = self.poll(elapsed)? {
            return Ok(outcome);
        }

        if self.pending_command {
            return self.finish(SessionStopReason::CommandUnacknowledged);
        }

        if self.last_observation.is_some_and(|last| elapsed <= last) {
            return self.finish(SessionStopReason::ClockOrder);
        }

        if self.last_frame.is_some_and(|last| frame.sampled_at <= last) {
            return self.finish(SessionStopReason::FrameOrder);
        }

        let (raw_percent, requested, emergency) = match self.safety.evaluate(frame, now) {
            SafetyOutcome::Normal(decision) => {
                (decision.demand_percent, decision.demand_percent, false)
            }

            SafetyOutcome::Emergency { decision, .. } => (decision.demand_percent, 100, true),

            SafetyOutcome::RecoveryRequired(fault) => {
                return self.finish(SessionStopReason::Safety(fault));
            }
        };

        let stabilized = match self.hysteresis.update(requested, elapsed) {
            Ok(decision) => decision,

            Err(error) => {
                return self.finish(SessionStopReason::Hysteresis(error));
            }
        };

        let limited = match self.limiter.update(stabilized.stabilized_percent, elapsed) {
            Ok(decision) => decision,

            Err(error) => {
                return self.finish(SessionStopReason::RateLimiter(error));
            }
        };

        // Simulation only. No hardware command is issued.
        if matches!(self.recovery.state(), RecoveryState::MonitoringOnly) {
            self.recovery.apply(RecoveryEvent::StartOverride)?;
        }

        self.pending_command = true;

        self.last_observation = Some(elapsed);
        self.last_frame = Some(frame.sampled_at);

        Ok(SessionOutcome::Demand {
            profile: self.profile,
            raw_percent,
            stabilized_percent: stabilized.stabilized_percent,
            output_percent: limited.output_percent,
            emergency,
        })
    }
}

impl SimulatedControlSession {
    pub fn acknowledge_command(
        &mut self,
        result: Result<(), ControlError>,
    ) -> Result<Option<SessionOutcome>, TransitionError> {
        if self.stopped {
            return Ok(Some(SessionOutcome::Locked));
        }

        if !self.pending_command {
            return self
                .finish(SessionStopReason::UnexpectedAcknowledgment)
                .map(Some);
        }

        self.pending_command = false;

        match result {
            Ok(()) => {
                if matches!(self.recovery.state(), RecoveryState::ApplyingOverride) {
                    self.recovery.apply(RecoveryEvent::OverrideAccepted)?;
                }

                Ok(None)
            }

            Err(error) => self
                .finish(SessionStopReason::CommandFailed(format!("{error:?}")))
                .map(Some),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::{
        cooling_profile::CoolingPreset,
        models::SensorValue,
        telemetry::{BackendStatus, MetricId, MetricKind, MetricReading, TelemetrySource},
    };

    use std::{path::PathBuf, time::UNIX_EPOCH};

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

    fn limits() -> Vec<SensorThermalLimits> {
        vec![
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
        ]
    }

    fn config() -> SessionConfig {
        SessionConfig {
            lease: Duration::from_secs(10),
            max_frame_age: Duration::from_secs(2),
            max_collection_duration: Duration::from_millis(500),
        }
    }

    fn session() -> SimulatedControlSession {
        let profile =
            CoolingProfile::simulated_preset(CoolingPreset::Balanced, cpu_id(), gpu_id()).unwrap();

        SimulatedControlSession::new(profile, limits(), config()).unwrap()
    }

    fn reading(id: MetricId, temperature: f64) -> MetricReading {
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

    fn frame(seconds: u64, cpu: f64, gpu: f64) -> TelemetryFrame {
        TelemetryFrame {
            sampled_at: UNIX_EPOCH + Duration::from_secs(100 + seconds),

            collection_duration: Duration::from_millis(100),

            hwmon_status: BackendStatus::Ready,
            nvidia_status: BackendStatus::Ready,

            metrics: vec![reading(cpu_id(), cpu), reading(gpu_id(), gpu)],

            warnings: Vec::new(),
        }
    }

    fn step(
        session: &mut SimulatedControlSession,
        seconds: u64,
        cpu: f64,
        gpu: f64,
    ) -> SessionOutcome {
        let telemetry = frame(seconds, cpu, gpu);

        let outcome = session
            .process(
                &telemetry,
                telemetry.sampled_at + Duration::from_millis(100),
                Duration::from_secs(seconds),
            )
            .unwrap();

        if matches!(&outcome, SessionOutcome::Demand { .. }) {
            assert!(session.acknowledge_command(Ok(())).unwrap().is_none());
        }

        outcome
    }

    #[test]
    fn rejects_automatic_managed_session() {
        let result = SimulatedControlSession::new(CoolingProfile::automatic(), limits(), config());

        assert!(matches!(result, Err(SessionBuildError::AutomaticProfile)));
    }

    #[test]
    fn produces_normal_cooling_demand() {
        let mut session = session();

        let outcome = step(&mut session, 0, 60.0, 60.0);

        assert!(matches!(
            outcome,
            SessionOutcome::Demand {
                raw_percent: 65,
                output_percent: 65,
                emergency: false,
                ..
            }
        ));

        assert!(matches!(
            session.recovery().state(),
            RecoveryState::OverrideActive
        ));
    }

    #[test]
    fn increases_immediately_during_emergency() {
        let mut session = session();

        step(&mut session, 0, 50.0, 50.0);

        let outcome = step(&mut session, 1, 75.0, 50.0);

        assert!(matches!(
            outcome,
            SessionOutcome::Demand {
                output_percent: 100,
                emergency: true,
                ..
            }
        ));
    }

    #[test]
    fn retains_cooling_after_emergency_ends() {
        let mut session = session();

        step(&mut session, 0, 75.0, 50.0);

        let outcome = step(&mut session, 1, 50.0, 50.0);

        assert!(matches!(
            outcome,
            SessionOutcome::Demand {
                output_percent: 100,
                emergency: false,
                ..
            }
        ));
    }

    #[test]
    fn decreases_gradually_after_emergency() {
        let mut session = session();

        step(&mut session, 0, 75.0, 50.0);

        for seconds in 1..=3 {
            step(&mut session, seconds, 50.0, 50.0);
        }

        let outcome = step(&mut session, 4, 50.0, 50.0);

        assert!(matches!(
            outcome,
            SessionOutcome::Demand {
                output_percent: 98,
                emergency: false,
                ..
            }
        ));
    }

    #[test]
    fn rejects_duplicate_telemetry_frames() {
        let mut session = session();

        step(&mut session, 0, 50.0, 50.0);

        let telemetry = frame(0, 50.0, 50.0);

        let outcome = session
            .process(
                &telemetry,
                telemetry.sampled_at + Duration::from_secs(1),
                Duration::from_secs(1),
            )
            .unwrap();

        assert!(matches!(
            outcome,
            SessionOutcome::Stopped {
                reason: SessionStopReason::FrameOrder,
                action: RecoveryAction::RequestAutomatic,
            }
        ));
    }

    #[test]
    fn invalid_first_frame_never_starts_override() {
        let mut session = session();
        let mut telemetry = frame(0, 50.0, 50.0);

        telemetry.metrics.pop();

        let outcome = session
            .process(
                &telemetry,
                telemetry.sampled_at + Duration::from_millis(100),
                Duration::ZERO,
            )
            .unwrap();

        assert!(matches!(
            outcome,
            SessionOutcome::Stopped {
                action: RecoveryAction::None,
                ..
            }
        ));

        assert!(session.is_locked());

        assert!(matches!(
            session.recovery().state(),
            RecoveryState::MonitoringOnly
        ));
    }

    #[test]
    fn requests_recovery_on_sensor_loss() {
        let mut session = session();

        step(&mut session, 0, 50.0, 50.0);

        let mut telemetry = frame(1, 50.0, 50.0);

        telemetry.metrics.pop();

        let outcome = session
            .process(
                &telemetry,
                telemetry.sampled_at + Duration::from_millis(100),
                Duration::from_secs(1),
            )
            .unwrap();

        assert!(matches!(
            outcome,
            SessionOutcome::Stopped {
                reason: SessionStopReason::Safety(_),
                action: RecoveryAction::RequestAutomatic,
            }
        ));

        assert!(session.is_locked());
    }

    #[test]
    fn requires_separate_recovery_verification() {
        let mut session = session();

        step(&mut session, 0, 50.0, 50.0);

        session.request_stop().unwrap();

        assert!(session.verify_recovery(true).is_err());

        let action = session.acknowledge_automatic(true).unwrap();

        assert!(matches!(action, RecoveryAction::VerifyRecovery));

        session.verify_recovery(true).unwrap();

        assert!(matches!(
            session.recovery().state(),
            RecoveryState::RecoveredLocked
        ));

        assert!(matches!(
            step(&mut session, 1, 50.0, 50.0),
            SessionOutcome::Locked
        ));
    }

    #[test]
    fn detects_telemetry_gap_without_new_frame() {
        let mut session = session();

        step(&mut session, 0, 50.0, 50.0);

        let outcome = session.poll(Duration::from_secs(4)).unwrap();

        assert!(matches!(
            outcome,
            Some(SessionOutcome::Stopped {
                reason: SessionStopReason::TelemetryGap,
                action: RecoveryAction::RequestAutomatic,
            })
        ));
    }

    #[test]
    fn expires_session_lease() {
        let mut session = session();

        step(&mut session, 0, 50.0, 50.0);

        let outcome = session.poll(Duration::from_secs(10)).unwrap();

        assert!(matches!(
            outcome,
            Some(SessionOutcome::Stopped {
                reason: SessionStopReason::LeaseExpired,
                action: RecoveryAction::RequestAutomatic,
            })
        ));
    }

    #[test]
    fn rejects_backward_monotonic_time() {
        let mut session = session();

        step(&mut session, 1, 50.0, 50.0);

        let outcome = session.poll(Duration::ZERO).unwrap();

        assert!(matches!(
            outcome,
            Some(SessionOutcome::Stopped {
                reason: SessionStopReason::ClockOrder,
                action: RecoveryAction::RequestAutomatic,
            })
        ));
    }
}
