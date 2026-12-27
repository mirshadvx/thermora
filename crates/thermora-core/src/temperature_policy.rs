use std::collections::HashSet;

use crate::{
    fan_curve::FanCurve,
    models::SensorValue,
    telemetry::{BackendStatus, MetricId, MetricKind, TelemetryFrame},
};

#[derive(Debug, Clone)]
pub struct TemperatureRule {
    pub metric_id: MetricId,
    pub curve: FanCurve,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SensorDemand {
    pub metric_id: MetricId,
    pub temperature_mc: i32,
    pub demand_percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoolingDecision {
    pub demand_percent: u8,
    pub contributions: Vec<SensorDemand>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemperaturePolicyError {
    EmptyPolicy,
    DuplicateRule(MetricId),
    NonTemperatureMetric(MetricId),
    BackendNotReady(MetricId),
    MissingReading(MetricId),
    DuplicateReading(MetricId),
    UnavailableReading { metric_id: MetricId, reason: String },
    InvalidReadingType(MetricId),
    InvalidTemperature(MetricId),
}

#[derive(Debug, Clone)]
pub struct TemperaturePolicy {
    rules: Vec<TemperatureRule>,
}
impl TemperaturePolicy {
    pub fn new(rules: Vec<TemperatureRule>) -> Result<Self, TemperaturePolicyError> {
        if rules.is_empty() {
            return Err(TemperaturePolicyError::EmptyPolicy);
        }

        let mut seen = HashSet::new();

        for rule in &rules {
            let kind = match &rule.metric_id {
                MetricId::Hwmon { kind, .. } | MetricId::Nvidia { kind, .. } => kind,
            };

            if *kind != MetricKind::Temperature {
                return Err(TemperaturePolicyError::NonTemperatureMetric(
                    rule.metric_id.clone(),
                ));
            }

            if !seen.insert(rule.metric_id.clone()) {
                return Err(TemperaturePolicyError::DuplicateRule(
                    rule.metric_id.clone(),
                ));
            }
        }

        Ok(Self { rules })
    }

    pub fn rules(&self) -> &[TemperatureRule] {
        &self.rules
    }
}

impl TemperaturePolicy {
    pub fn evaluate(
        &self,
        frame: &TelemetryFrame,
    ) -> Result<CoolingDecision, TemperaturePolicyError> {
        let mut contributions = Vec::with_capacity(self.rules.len());
        let mut demand_percent = 0;

        for rule in &self.rules {
            let temperature_mc = Self::read_temperature(frame, &rule.metric_id)?;

            let sensor_demand = rule.curve.evaluate(temperature_mc);

            demand_percent = demand_percent.max(sensor_demand);

            contributions.push(SensorDemand {
                metric_id: rule.metric_id.clone(),
                temperature_mc,
                demand_percent: sensor_demand,
            });
        }

        Ok(CoolingDecision {
            demand_percent,
            contributions,
        })
    }

    fn read_temperature(
        frame: &TelemetryFrame,
        metric_id: &MetricId,
    ) -> Result<i32, TemperaturePolicyError> {
        let backend_status = match metric_id {
            MetricId::Hwmon { .. } => &frame.hwmon_status,
            MetricId::Nvidia { .. } => &frame.nvidia_status,
        };

        if !matches!(backend_status, BackendStatus::Ready) {
            return Err(TemperaturePolicyError::BackendNotReady(metric_id.clone()));
        }

        let mut matching = frame
            .metrics
            .iter()
            .filter(|reading| reading.id.as_ref() == Some(metric_id));

        let reading = matching
            .next()
            .ok_or_else(|| TemperaturePolicyError::MissingReading(metric_id.clone()))?;

        if matching.next().is_some() {
            return Err(TemperaturePolicyError::DuplicateReading(metric_id.clone()));
        }

        if reading.kind != MetricKind::Temperature {
            return Err(TemperaturePolicyError::InvalidReadingType(
                metric_id.clone(),
            ));
        }

        let temperature = match &reading.value {
            Ok(SensorValue::TemperatureCelsius(value)) => *value,

            Ok(_) => {
                return Err(TemperaturePolicyError::InvalidReadingType(
                    metric_id.clone(),
                ));
            }

            Err(reason) => {
                return Err(TemperaturePolicyError::UnavailableReading {
                    metric_id: metric_id.clone(),
                    reason: reason.clone(),
                });
            }
        };

        let millidegrees = (temperature * 1000.0).round();

        if !millidegrees.is_finite()
            || millidegrees < f64::from(i32::MIN)
            || millidegrees > f64::from(i32::MAX)
        {
            return Err(TemperaturePolicyError::InvalidTemperature(
                metric_id.clone(),
            ));
        }

        Ok(millidegrees as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::{
        fan_curve::CurvePoint,
        telemetry::{MetricReading, TelemetrySource},
    };

    use std::{
        path::PathBuf,
        time::{Duration, SystemTime},
    };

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

    fn curve(points: [(i32, u8); 3]) -> FanCurve {
        FanCurve::new(
            points
                .into_iter()
                .map(|(temperature_mc, demand_percent)| CurvePoint {
                    temperature_mc,
                    demand_percent,
                })
                .collect(),
        )
        .unwrap()
    }

    fn policy() -> TemperaturePolicy {
        TemperaturePolicy::new(vec![
            TemperatureRule {
                metric_id: cpu_id(),
                curve: curve([(40_000, 30), (60_000, 55), (80_000, 100)]),
            },
            TemperatureRule {
                metric_id: gpu_id(),
                curve: curve([(40_000, 25), (60_000, 65), (80_000, 100)]),
            },
        ])
        .unwrap()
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
            sampled_at: SystemTime::now(),
            collection_duration: Duration::ZERO,
            hwmon_status: BackendStatus::Ready,
            nvidia_status: BackendStatus::Ready,
            metrics: vec![reading(cpu_id(), cpu), reading(gpu_id(), gpu)],
            warnings: Vec::new(),
        }
    }

    #[test]
    fn rejects_empty_policy() {
        assert_eq!(
            TemperaturePolicy::new(vec![]).unwrap_err(),
            TemperaturePolicyError::EmptyPolicy
        );
    }

    #[test]
    fn rejects_duplicate_rules() {
        let rule = policy().rules()[0].clone();

        assert_eq!(
            TemperaturePolicy::new(vec![rule.clone(), rule]).unwrap_err(),
            TemperaturePolicyError::DuplicateRule(cpu_id())
        );
    }

    #[test]
    fn rejects_non_temperature_metric() {
        let id = MetricId::Hwmon {
            location: PathBuf::from("/simulated/fan"),
            driver: String::from("hp"),
            kind: MetricKind::FanSpeed,
            channel: 1,
        };

        let rule = TemperatureRule {
            metric_id: id.clone(),
            curve: policy().rules()[0].curve.clone(),
        };

        assert_eq!(
            TemperaturePolicy::new(vec![rule]).unwrap_err(),
            TemperaturePolicyError::NonTemperatureMetric(id)
        );
    }

    #[test]
    fn selects_maximum_cooling_demand() {
        let decision = policy().evaluate(&frame(50.0, 70.0)).unwrap();

        assert_eq!(decision.demand_percent, 83);
        assert_eq!(decision.contributions.len(), 2);
        assert_eq!(decision.contributions[0].demand_percent, 43);
        assert_eq!(decision.contributions[1].demand_percent, 83);
    }

    #[test]
    fn compares_demands_not_raw_temperatures() {
        let decision = policy().evaluate(&frame(60.0, 58.0)).unwrap();

        assert_eq!(decision.contributions[0].demand_percent, 55);
        assert_eq!(decision.contributions[1].demand_percent, 61);
        assert_eq!(decision.demand_percent, 61);
    }

    #[test]
    fn rejects_missing_required_sensor() {
        let mut telemetry = frame(50.0, 70.0);
        telemetry.metrics.pop();

        assert_eq!(
            policy().evaluate(&telemetry).unwrap_err(),
            TemperaturePolicyError::MissingReading(gpu_id())
        );
    }

    #[test]
    fn rejects_disabled_backend() {
        let mut telemetry = frame(50.0, 70.0);
        telemetry.nvidia_status = BackendStatus::Disabled;

        assert_eq!(
            policy().evaluate(&telemetry).unwrap_err(),
            TemperaturePolicyError::BackendNotReady(gpu_id())
        );
    }

    #[test]
    fn rejects_unavailable_reading() {
        let mut telemetry = frame(50.0, 70.0);

        telemetry.metrics[1].value = Err(String::from("GPU unavailable"));

        assert_eq!(
            policy().evaluate(&telemetry).unwrap_err(),
            TemperaturePolicyError::UnavailableReading {
                metric_id: gpu_id(),
                reason: String::from("GPU unavailable"),
            }
        );
    }

    #[test]
    fn rejects_duplicate_readings() {
        let mut telemetry = frame(50.0, 70.0);

        telemetry.metrics.push(reading(cpu_id(), 55.0));

        assert_eq!(
            policy().evaluate(&telemetry).unwrap_err(),
            TemperaturePolicyError::DuplicateReading(cpu_id())
        );
    }

    #[test]
    fn rejects_wrong_reading_type() {
        let mut telemetry = frame(50.0, 70.0);

        telemetry.metrics[0].value = Ok(SensorValue::FanRpm(2700));

        assert_eq!(
            policy().evaluate(&telemetry).unwrap_err(),
            TemperaturePolicyError::InvalidReadingType(cpu_id())
        );
    }

    #[test]
    fn rejects_non_finite_temperature() {
        for temperature in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                policy().evaluate(&frame(temperature, 50.0)).unwrap_err(),
                TemperaturePolicyError::InvalidTemperature(cpu_id())
            );
        }
    }

    #[test]
    fn rejects_temperature_overflow() {
        assert_eq!(
            policy().evaluate(&frame(f64::MAX, 50.0)).unwrap_err(),
            TemperaturePolicyError::InvalidTemperature(cpu_id())
        );
    }
}
