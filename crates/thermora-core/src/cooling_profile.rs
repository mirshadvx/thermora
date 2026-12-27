use std::time::Duration;

use crate::{
    fan_curve::{CurveError, CurvePoint, FanCurve},
    hysteresis::{Hysteresis, HysteresisError},
    rate_limiter::{RateLimitError, RateLimiter},
    telemetry::MetricId,
    temperature_policy::{TemperaturePolicy, TemperaturePolicyError, TemperatureRule},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoolingProfileKind {
    Automatic,
    Silent,
    Balanced,
    Performance,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoolingPreset {
    Silent,
    Balanced,
    Performance,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileError {
    Curve(CurveError),
    TemperaturePolicy(TemperaturePolicyError),
    Hysteresis(HysteresisError),
    RateLimiter(RateLimitError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransitionSettings {
    decrease_threshold: u8,
    decrease_hold: Duration,
    decrease_rate: u8,
    max_observation_gap: Duration,
}

#[derive(Debug, Clone)]
pub struct ManagedCoolingProfile {
    policy: TemperaturePolicy,
    transitions: TransitionSettings,
}

#[derive(Debug, Clone)]
pub struct CoolingProfile {
    kind: CoolingProfileKind,
    managed: Option<ManagedCoolingProfile>,
}

impl TransitionSettings {
    pub fn new(
        decrease_threshold: u8,
        decrease_hold: Duration,
        decrease_rate: u8,
        max_observation_gap: Duration,
    ) -> Result<Self, ProfileError> {
        let settings = Self {
            decrease_threshold,
            decrease_hold,
            decrease_rate,
            max_observation_gap,
        };

        settings.build_session()?;

        Ok(settings)
    }

    pub fn decrease_threshold(&self) -> u8 {
        self.decrease_threshold
    }

    pub fn decrease_hold(&self) -> Duration {
        self.decrease_hold
    }

    pub fn decrease_rate(&self) -> u8 {
        self.decrease_rate
    }

    pub fn max_observation_gap(&self) -> Duration {
        self.max_observation_gap
    }

    pub fn build_session(&self) -> Result<(Hysteresis, RateLimiter), ProfileError> {
        let hysteresis = Hysteresis::new(self.decrease_threshold, self.decrease_hold)
            .map_err(ProfileError::Hysteresis)?;

        let limiter = RateLimiter::new(self.decrease_rate, self.max_observation_gap)
            .map_err(ProfileError::RateLimiter)?;

        Ok((hysteresis, limiter))
    }
}

impl ManagedCoolingProfile {
    pub fn policy(&self) -> &TemperaturePolicy {
        &self.policy
    }

    pub fn transitions(&self) -> TransitionSettings {
        self.transitions
    }
}

impl CoolingProfile {
    pub fn automatic() -> Self {
        Self {
            kind: CoolingProfileKind::Automatic,
            managed: None,
        }
    }

    pub fn custom(policy: TemperaturePolicy, transitions: TransitionSettings) -> Self {
        Self {
            kind: CoolingProfileKind::Custom,
            managed: Some(ManagedCoolingProfile {
                policy,
                transitions,
            }),
        }
    }

    pub fn kind(&self) -> CoolingProfileKind {
        self.kind
    }

    pub fn managed(&self) -> Option<&ManagedCoolingProfile> {
        self.managed.as_ref()
    }
}

impl Default for CoolingProfile {
    fn default() -> Self {
        Self::automatic()
    }
}

impl CoolingProfile {
    pub fn simulated_preset(
        preset: CoolingPreset,
        cpu_id: MetricId,
        gpu_id: MetricId,
    ) -> Result<Self, ProfileError> {
        let (kind, cpu_points, gpu_points, decrease_threshold, hold_seconds, decrease_rate) =
            match preset {
                CoolingPreset::Silent => (
                    CoolingProfileKind::Silent,
                    [(40_000, 25), (60_000, 45), (80_000, 100)],
                    [(40_000, 20), (60_000, 55), (80_000, 100)],
                    7,
                    4,
                    2,
                ),

                CoolingPreset::Balanced => (
                    CoolingProfileKind::Balanced,
                    [(40_000, 30), (60_000, 55), (80_000, 100)],
                    [(40_000, 25), (60_000, 65), (80_000, 100)],
                    5,
                    3,
                    2,
                ),

                CoolingPreset::Performance => (
                    CoolingProfileKind::Performance,
                    [(40_000, 45), (60_000, 75), (80_000, 100)],
                    [(40_000, 40), (60_000, 85), (80_000, 100)],
                    3,
                    5,
                    1,
                ),
            };

        let policy = TemperaturePolicy::new(vec![
            TemperatureRule {
                metric_id: cpu_id,
                curve: Self::build_curve(cpu_points)?,
            },
            TemperatureRule {
                metric_id: gpu_id,
                curve: Self::build_curve(gpu_points)?,
            },
        ])
        .map_err(ProfileError::TemperaturePolicy)?;

        let transitions = TransitionSettings::new(
            decrease_threshold,
            Duration::from_secs(hold_seconds),
            decrease_rate,
            Duration::from_secs(3),
        )?;

        Ok(Self {
            kind,
            managed: Some(ManagedCoolingProfile {
                policy,
                transitions,
            }),
        })
    }

    fn build_curve(points: [(i32, u8); 3]) -> Result<FanCurve, ProfileError> {
        FanCurve::new(
            points
                .into_iter()
                .map(|(temperature_mc, demand_percent)| CurvePoint {
                    temperature_mc,
                    demand_percent,
                })
                .collect(),
        )
        .map_err(ProfileError::Curve)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::telemetry::MetricKind;
    use std::path::PathBuf;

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

    fn preset(preset: CoolingPreset) -> CoolingProfile {
        CoolingProfile::simulated_preset(preset, cpu_id(), gpu_id()).unwrap()
    }

    #[test]
    fn defaults_to_automatic() {
        let profile = CoolingProfile::default();

        assert_eq!(profile.kind(), CoolingProfileKind::Automatic);

        assert!(profile.managed().is_none());
    }

    #[test]
    fn creates_all_builtin_presets() {
        let cases = [
            (CoolingPreset::Silent, CoolingProfileKind::Silent),
            (CoolingPreset::Balanced, CoolingProfileKind::Balanced),
            (CoolingPreset::Performance, CoolingProfileKind::Performance),
        ];

        for (preset_kind, expected) in cases {
            let profile = preset(preset_kind);

            assert_eq!(profile.kind(), expected);
            assert_eq!(profile.managed().unwrap().policy().rules().len(), 2);
        }
    }

    #[test]
    fn preserves_preset_demand_ordering() {
        let silent = preset(CoolingPreset::Silent);
        let balanced = preset(CoolingPreset::Balanced);
        let performance = preset(CoolingPreset::Performance);

        let silent_rules = silent.managed().unwrap().policy().rules();

        let balanced_rules = balanced.managed().unwrap().policy().rules();

        let performance_rules = performance.managed().unwrap().policy().rules();

        for temperature in (20_000..=100_000).step_by(1000) {
            for index in 0..2 {
                let silent_demand = silent_rules[index].curve.evaluate(temperature);

                let balanced_demand = balanced_rules[index].curve.evaluate(temperature);

                let performance_demand = performance_rules[index].curve.evaluate(temperature);

                assert!(silent_demand <= balanced_demand);

                assert!(balanced_demand <= performance_demand);
            }
        }
    }

    #[test]
    fn preserves_custom_configuration() {
        let balanced = preset(CoolingPreset::Balanced);

        let policy = balanced.managed().unwrap().policy().clone();

        let settings =
            TransitionSettings::new(4, Duration::from_secs(2), 3, Duration::from_secs(4)).unwrap();

        let custom = CoolingProfile::custom(policy, settings);

        assert_eq!(custom.kind(), CoolingProfileKind::Custom);

        assert_eq!(custom.managed().unwrap().transitions(), settings);

        assert_eq!(custom.managed().unwrap().policy().rules().len(), 2);
    }

    #[test]
    fn rejects_duplicate_sensor_ids() {
        let id = cpu_id();

        let result =
            CoolingProfile::simulated_preset(CoolingPreset::Balanced, id.clone(), id.clone());

        assert_eq!(
            result.unwrap_err(),
            ProfileError::TemperaturePolicy(TemperaturePolicyError::DuplicateRule(id))
        );
    }

    #[test]
    fn rejects_non_temperature_sensors() {
        let fan_id = MetricId::Hwmon {
            location: PathBuf::from("/simulated/fan"),
            driver: String::from("hp"),
            kind: MetricKind::FanSpeed,
            channel: 1,
        };

        let result =
            CoolingProfile::simulated_preset(CoolingPreset::Balanced, fan_id.clone(), gpu_id());

        assert_eq!(
            result.unwrap_err(),
            ProfileError::TemperaturePolicy(TemperaturePolicyError::NonTemperatureMetric(fan_id))
        );
    }

    #[test]
    fn rejects_invalid_hysteresis_settings() {
        let result = TransitionSettings::new(0, Duration::from_secs(3), 2, Duration::from_secs(3));

        assert_eq!(
            result.unwrap_err(),
            ProfileError::Hysteresis(HysteresisError::InvalidDecreaseThreshold)
        );
    }

    #[test]
    fn rejects_invalid_decrease_rate() {
        let result = TransitionSettings::new(5, Duration::from_secs(3), 0, Duration::from_secs(3));

        assert_eq!(
            result.unwrap_err(),
            ProfileError::RateLimiter(RateLimitError::InvalidDecreaseRate)
        );
    }

    #[test]
    fn rejects_invalid_observation_gap() {
        let result = TransitionSettings::new(5, Duration::from_secs(3), 2, Duration::ZERO);

        assert_eq!(
            result.unwrap_err(),
            ProfileError::RateLimiter(RateLimitError::InvalidObservationGap)
        );
    }

    #[test]
    fn creates_independent_runtime_sessions() {
        let profile = preset(CoolingPreset::Balanced);

        let settings = profile.managed().unwrap().transitions();

        let (mut hysteresis_a, mut limiter_a) = settings.build_session().unwrap();

        let (hysteresis_b, limiter_b) = settings.build_session().unwrap();

        hysteresis_a.update(80, Duration::ZERO).unwrap();

        limiter_a.update(80, Duration::ZERO).unwrap();

        assert_eq!(hysteresis_a.current_output(), Some(80));
        assert_eq!(limiter_a.current_output(), Some(80));

        assert_eq!(hysteresis_b.current_output(), None);
        assert_eq!(limiter_b.current_output(), None);
    }
}
