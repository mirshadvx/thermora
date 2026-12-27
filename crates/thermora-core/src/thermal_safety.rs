use std::{
    collections::HashMap,
    time::{Duration, SystemTime},
};

use crate::{
    telemetry::{MetricId, TelemetryFrame},
    temperature_policy::{CoolingDecision, TemperaturePolicy, TemperaturePolicyError},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SensorThermalLimits {
    pub metric_id: MetricId,
    pub minimum_mc: i32,
    pub maximum_mc: i32,
    pub critical_mc: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafetyConfigError {
    InvalidTiming,
    InvalidLimits(MetricId),
    DuplicateLimits(MetricId),
    UnexpectedSensor(MetricId),
    MissingLimits(MetricId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafetyFault {
    FutureFrame,
    StaleFrame,
    CollectionOverrun,
    TemperaturePolicy(TemperaturePolicyError),
    MissingLimits(MetricId),
    ImplausibleTemperature {
        metric_id: MetricId,
        temperature_mc: i32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafetyOutcome {
    Normal(CoolingDecision),

    Emergency {
        decision: CoolingDecision,
        critical_sensors: Vec<MetricId>,
    },

    RecoveryRequired(SafetyFault),
}

#[derive(Debug, Clone)]
pub struct ThermalSafetyPolicy {
    policy: TemperaturePolicy,
    limits: HashMap<MetricId, SensorThermalLimits>,
    max_frame_age: Duration,
    max_collection_duration: Duration,
}

impl ThermalSafetyPolicy {
    pub fn new(
        policy: TemperaturePolicy,
        limits: Vec<SensorThermalLimits>,
        max_frame_age: Duration,
        max_collection_duration: Duration,
    ) -> Result<Self, SafetyConfigError> {
        if max_frame_age.is_zero()
            || max_collection_duration.is_zero()
            || max_collection_duration > max_frame_age
        {
            return Err(SafetyConfigError::InvalidTiming);
        }

        let mut indexed_limits = HashMap::new();

        for limit in limits {
            let id = limit.metric_id.clone();

            if limit.minimum_mc >= limit.critical_mc || limit.critical_mc >= limit.maximum_mc {
                return Err(SafetyConfigError::InvalidLimits(id));
            }

            let configured = policy.rules().iter().any(|rule| rule.metric_id == id);

            if !configured {
                return Err(SafetyConfigError::UnexpectedSensor(id));
            }

            if indexed_limits.insert(id.clone(), limit).is_some() {
                return Err(SafetyConfigError::DuplicateLimits(id));
            }
        }

        for rule in policy.rules() {
            if !indexed_limits.contains_key(&rule.metric_id) {
                return Err(SafetyConfigError::MissingLimits(rule.metric_id.clone()));
            }
        }

        Ok(Self {
            policy,
            limits: indexed_limits,
            max_frame_age,
            max_collection_duration,
        })
    }
}

impl ThermalSafetyPolicy {
    pub fn evaluate(&self, frame: &TelemetryFrame, now: SystemTime) -> SafetyOutcome {
        let age = match now.duration_since(frame.sampled_at) {
            Ok(age) => age,

            Err(_) => {
                return SafetyOutcome::RecoveryRequired(SafetyFault::FutureFrame);
            }
        };

        if age > self.max_frame_age {
            return SafetyOutcome::RecoveryRequired(SafetyFault::StaleFrame);
        }

        if frame.collection_duration > self.max_collection_duration {
            return SafetyOutcome::RecoveryRequired(SafetyFault::CollectionOverrun);
        }

        let decision = match self.policy.evaluate(frame) {
            Ok(decision) => decision,

            Err(error) => {
                return SafetyOutcome::RecoveryRequired(SafetyFault::TemperaturePolicy(error));
            }
        };

        let mut critical_sensors = Vec::new();

        for contribution in &decision.contributions {
            let Some(limits) = self.limits.get(&contribution.metric_id) else {
                return SafetyOutcome::RecoveryRequired(SafetyFault::MissingLimits(
                    contribution.metric_id.clone(),
                ));
            };

            let temperature = contribution.temperature_mc;

            if temperature < limits.minimum_mc || temperature > limits.maximum_mc {
                return SafetyOutcome::RecoveryRequired(SafetyFault::ImplausibleTemperature {
                    metric_id: contribution.metric_id.clone(),
                    temperature_mc: temperature,
                });
            }

            if temperature >= limits.critical_mc {
                critical_sensors.push(contribution.metric_id.clone());
            }
        }

        if critical_sensors.is_empty() {
            SafetyOutcome::Normal(decision)
        } else {
            SafetyOutcome::Emergency {
                decision,
                critical_sensors,
            }
        }
    }
}

impl SafetyOutcome {
    pub fn requested_percent(&self) -> Option<u8> {
        match self {
            Self::Normal(decision) => Some(decision.demand_percent),

            Self::Emergency { .. } => Some(100),

            Self::RecoveryRequired(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::{
        cooling_profile::{CoolingPreset, CoolingProfile},
        models::SensorValue,
        telemetry::{BackendStatus, MetricKind, MetricReading, TelemetrySource},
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

    fn policy() -> TemperaturePolicy {
        CoolingProfile::simulated_preset(CoolingPreset::Balanced, cpu_id(), gpu_id())
            .unwrap()
            .managed()
            .unwrap()
            .policy()
            .clone()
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

    fn build(limits: Vec<SensorThermalLimits>) -> Result<ThermalSafetyPolicy, SafetyConfigError> {
        ThermalSafetyPolicy::new(
            policy(),
            limits,
            Duration::from_secs(2),
            Duration::from_millis(500),
        )
    }

    fn safety() -> ThermalSafetyPolicy {
        build(limits()).unwrap()
    }

    fn timestamp() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(100)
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

    fn frame(cpu: f64, gpu: f64) -> TelemetryFrame {
        TelemetryFrame {
            sampled_at: timestamp(),
            collection_duration: Duration::from_millis(100),
            hwmon_status: BackendStatus::Ready,
            nvidia_status: BackendStatus::Ready,
            metrics: vec![reading(cpu_id(), cpu), reading(gpu_id(), gpu)],
            warnings: Vec::new(),
        }
    }

    fn now() -> SystemTime {
        timestamp() + Duration::from_secs(1)
    }

    #[test]
    fn rejects_invalid_timing() {
        let result = ThermalSafetyPolicy::new(
            policy(),
            limits(),
            Duration::from_secs(1),
            Duration::from_secs(2),
        );

        assert_eq!(result.unwrap_err(), SafetyConfigError::InvalidTiming);
    }

    #[test]
    fn rejects_invalid_thermal_limits() {
        let mut configuration = limits();

        configuration[0].critical_mc = 110_000;

        assert_eq!(
            build(configuration).unwrap_err(),
            SafetyConfigError::InvalidLimits(cpu_id())
        );
    }

    #[test]
    fn rejects_missing_sensor_limits() {
        let mut configuration = limits();

        configuration.pop();

        assert_eq!(
            build(configuration).unwrap_err(),
            SafetyConfigError::MissingLimits(gpu_id())
        );
    }

    #[test]
    fn rejects_duplicate_sensor_limits() {
        let mut configuration = limits();

        configuration.push(configuration[0].clone());

        assert_eq!(
            build(configuration).unwrap_err(),
            SafetyConfigError::DuplicateLimits(cpu_id())
        );
    }

    #[test]
    fn rejects_unexpected_sensor_limits() {
        let mut configuration = limits();

        let unknown = MetricId::Nvidia {
            uuid: String::from("unknown-gpu"),
            kind: MetricKind::Temperature,
        };

        configuration.push(SensorThermalLimits {
            metric_id: unknown.clone(),
            minimum_mc: 0,
            maximum_mc: 100_000,
            critical_mc: 70_000,
        });

        assert_eq!(
            build(configuration).unwrap_err(),
            SafetyConfigError::UnexpectedSensor(unknown)
        );
    }

    #[test]
    fn accepts_normal_telemetry() {
        let outcome = safety().evaluate(&frame(60.0, 60.0), now());

        assert!(matches!(&outcome, SafetyOutcome::Normal(_)));

        assert_eq!(outcome.requested_percent(), Some(65));
    }

    #[test]
    fn triggers_emergency_at_critical_threshold() {
        let outcome = safety().evaluate(&frame(75.0, 50.0), now());

        match &outcome {
            SafetyOutcome::Emergency {
                critical_sensors, ..
            } => {
                assert_eq!(critical_sensors, &vec![cpu_id()]);
            }

            other => panic!("Expected emergency, got {other:?}"),
        }

        assert_eq!(outcome.requested_percent(), Some(100));
    }

    #[test]
    fn identifies_multiple_critical_sensors() {
        let outcome = safety().evaluate(&frame(80.0, 75.0), now());

        match outcome {
            SafetyOutcome::Emergency {
                critical_sensors, ..
            } => {
                assert_eq!(critical_sensors, vec![cpu_id(), gpu_id()]);
            }

            other => panic!("Expected emergency, got {other:?}"),
        }
    }

    #[test]
    fn rejects_stale_telemetry() {
        let evaluation_time = timestamp() + Duration::from_secs(10);

        let outcome = safety().evaluate(&frame(60.0, 60.0), evaluation_time);

        assert_eq!(
            outcome,
            SafetyOutcome::RecoveryRequired(SafetyFault::StaleFrame)
        );

        assert_eq!(outcome.requested_percent(), None);
    }

    #[test]
    fn rejects_future_dated_telemetry() {
        let evaluation_time = timestamp() - Duration::from_secs(1);

        let outcome = safety().evaluate(&frame(60.0, 60.0), evaluation_time);

        assert_eq!(
            outcome,
            SafetyOutcome::RecoveryRequired(SafetyFault::FutureFrame)
        );
    }

    #[test]
    fn rejects_excessive_collection_duration() {
        let mut telemetry = frame(60.0, 60.0);

        telemetry.collection_duration = Duration::from_millis(800);

        let outcome = safety().evaluate(&telemetry, now());

        assert_eq!(
            outcome,
            SafetyOutcome::RecoveryRequired(SafetyFault::CollectionOverrun)
        );
    }

    #[test]
    fn requests_recovery_when_sensor_disappears() {
        let mut telemetry = frame(60.0, 60.0);

        telemetry.metrics.pop();

        let outcome = safety().evaluate(&telemetry, now());

        assert_eq!(
            outcome,
            SafetyOutcome::RecoveryRequired(SafetyFault::TemperaturePolicy(
                TemperaturePolicyError::MissingReading(gpu_id())
            ))
        );
    }

    #[test]
    fn rejects_implausible_sensor_values() {
        for temperature in [-10.0, 150.0] {
            let outcome = safety().evaluate(&frame(temperature, 50.0), now());

            assert!(matches!(
                outcome,
                SafetyOutcome::RecoveryRequired(SafetyFault::ImplausibleTemperature { .. })
            ));
        }
    }

    #[test]
    fn requests_recovery_when_backend_is_disabled() {
        let mut telemetry = frame(60.0, 60.0);

        telemetry.nvidia_status = BackendStatus::Disabled;

        let outcome = safety().evaluate(&telemetry, now());

        assert_eq!(
            outcome,
            SafetyOutcome::RecoveryRequired(SafetyFault::TemperaturePolicy(
                TemperaturePolicyError::BackendNotReady(gpu_id())
            ))
        );
    }
}
