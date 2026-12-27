use std::collections::HashMap;
use std::time::SystemTime;

use crate::{MetricHistoryStore, MetricId, MetricKind, MetricTimeline, PointValue, SensorValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FanActivity {
    NoValidData,
    ZeroOnly,
    NonZeroOnly,
    Mixed,
}

#[derive(Debug)]
pub struct FanObservation {
    pub activity: FanActivity,
    pub valid: usize,
    pub missing: usize,
    pub unavailable: usize,
    pub zero_rpm: usize,
}

#[derive(Debug, Default, PartialEq)]
pub struct FanPairObservation {
    pub matched_samples: usize,
    pub both_running: usize,
    pub both_zero: usize,
    pub first_only: usize,
    pub second_only: usize,
    pub first_only_temperature_samples: usize,
    pub first_only_temperature_min: Option<f64>,
    pub first_only_temperature_max: Option<f64>,
}

pub fn observe_fan(timeline: &MetricTimeline) -> Option<FanObservation> {
    if timeline.kind != MetricKind::FanSpeed {
        return None;
    }

    let summary = timeline.summary();

    let activity = if summary.valid == 0 {
        FanActivity::NoValidData
    } else if summary.zero_rpm == summary.valid {
        FanActivity::ZeroOnly
    } else if summary.zero_rpm == 0 {
        FanActivity::NonZeroOnly
    } else {
        FanActivity::Mixed
    };

    Some(FanObservation {
        activity,
        valid: summary.valid,
        missing: summary.missing,
        unavailable: summary.unavailable,
        zero_rpm: summary.zero_rpm,
    })
}

fn timestamp_index(timeline: &MetricTimeline) -> HashMap<SystemTime, Option<f64>> {
    let mut index = HashMap::new();

    for point in timeline.points().iter() {
        let value = match &point.value {
            PointValue::Reading(SensorValue::FanRpm(rpm)) => Some(f64::from(*rpm)),

            PointValue::Reading(SensorValue::TemperatureCelsius(temp)) if temp.is_finite() => {
                Some(*temp)
            }

            _ => None,
        };

        index
            .entry(point.sampled_at)
            .and_modify(|existing| *existing = None)
            .or_insert(value);
    }

    index
}

pub fn observe_fan_pair(
    history: &MetricHistoryStore,
    first: &MetricId,
    second: &MetricId,
    temperature: &MetricId,
) -> Option<FanPairObservation> {
    let first_timeline = history.get(first)?;
    let second_timeline = history.get(second)?;
    let temperature_timeline = history.get(temperature)?;

    let first_index = timestamp_index(first_timeline);
    let second_index = timestamp_index(second_timeline);
    let temperature_index = timestamp_index(temperature_timeline);

    let mut observation = FanPairObservation::default();

    for (sampled_at, first_rpm) in &first_index {
        let Some(first_rpm) = first_rpm else {
            continue;
        };

        let Some(Some(second_rpm)) = second_index.get(sampled_at) else {
            continue;
        };

        observation.matched_samples += 1;

        match (*first_rpm > 0.0, *second_rpm > 0.0) {
            (true, true) => {
                observation.both_running += 1;
            }

            (false, false) => {
                observation.both_zero += 1;
            }

            (true, false) => {
                observation.first_only += 1;

                let Some(Some(temp)) = temperature_index.get(sampled_at) else {
                    continue;
                };

                observation.first_only_temperature_samples += 1;

                observation.first_only_temperature_min = Some(
                    observation
                        .first_only_temperature_min
                        .map_or(*temp, |current| current.min(*temp)),
                );

                observation.first_only_temperature_max = Some(
                    observation
                        .first_only_temperature_max
                        .map_or(*temp, |current| current.max(*temp)),
                );
            }

            (false, true) => {
                observation.second_only += 1;
            }
        }
    }

    Some(observation)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::PathBuf;
    use std::time::{Duration, UNIX_EPOCH};

    use crate::{BackendStatus, MetricReading, TelemetryFrame, TelemetrySource};

    fn metric(driver: &str, channel: u32, value: SensorValue) -> MetricReading {
        let kind = match value {
            SensorValue::FanRpm(_) => MetricKind::FanSpeed,

            SensorValue::TemperatureCelsius(_) => MetricKind::Temperature,
        };

        MetricReading {
            id: Some(MetricId::Hwmon {
                location: PathBuf::from(format!("/mock/{driver}")),
                driver: driver.to_string(),
                kind,
                channel,
            }),

            source: TelemetrySource::Hwmon,
            device_name: driver.to_string(),
            label: format!("Sensor {channel}"),
            kind,
            value: Ok(value),
        }
    }

    fn frame(seconds: u64, metrics: Vec<MetricReading>) -> TelemetryFrame {
        TelemetryFrame {
            sampled_at: UNIX_EPOCH + Duration::from_secs(seconds),

            collection_duration: Duration::ZERO,
            hwmon_status: BackendStatus::Ready,
            nvidia_status: BackendStatus::Disabled,
            metrics,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn identifies_zero_only_activity() {
        let mut history = MetricHistoryStore::new(10, 10).unwrap();

        let fan = metric("hp", 2, SensorValue::FanRpm(0));

        let id = fan.id.clone().unwrap();

        history.record(&frame(1, vec![fan]));

        let observation = observe_fan(history.get(&id).unwrap()).unwrap();

        assert_eq!(observation.activity, FanActivity::ZeroOnly);
    }

    #[test]
    fn identifies_mixed_activity() {
        let mut history = MetricHistoryStore::new(10, 10).unwrap();

        let first = metric("hp", 2, SensorValue::FanRpm(0));

        let id = first.id.clone().unwrap();

        history.record(&frame(1, vec![first]));

        history.record(&frame(2, vec![metric("hp", 2, SensorValue::FanRpm(2400))]));

        let observation = observe_fan(history.get(&id).unwrap()).unwrap();

        assert_eq!(observation.activity, FanActivity::Mixed);
    }

    #[test]
    fn handles_no_valid_data() {
        let mut history = MetricHistoryStore::new(10, 10).unwrap();

        let mut fan = metric("hp", 1, SensorValue::FanRpm(0));

        let id = fan.id.clone().unwrap();

        fan.value = Err("Read failure".to_string());

        history.record(&frame(1, vec![fan]));

        let observation = observe_fan(history.get(&id).unwrap()).unwrap();

        assert_eq!(observation.activity, FanActivity::NoValidData);

        assert_eq!(observation.unavailable, 1);
    }

    #[test]
    fn correlates_asymmetric_activity_with_temperature() {
        let mut history = MetricHistoryStore::new(10, 10).unwrap();

        let first = metric("hp", 1, SensorValue::FanRpm(2700));

        let second = metric("hp", 2, SensorValue::FanRpm(0));

        let cpu = metric("k10temp", 1, SensorValue::TemperatureCelsius(55.0));

        let first_id = first.id.clone().unwrap();
        let second_id = second.id.clone().unwrap();
        let cpu_id = cpu.id.clone().unwrap();

        history.record(&frame(1, vec![first, second, cpu]));

        history.record(&frame(
            2,
            vec![
                metric("hp", 1, SensorValue::FanRpm(2800)),
                metric("hp", 2, SensorValue::FanRpm(2400)),
                metric("k10temp", 1, SensorValue::TemperatureCelsius(65.0)),
            ],
        ));

        let observation = observe_fan_pair(&history, &first_id, &second_id, &cpu_id).unwrap();

        assert_eq!(observation.matched_samples, 2);
        assert_eq!(observation.first_only, 1);
        assert_eq!(observation.both_running, 1);

        assert_eq!(observation.first_only_temperature_max, Some(55.0));
    }

    #[test]
    fn does_not_pair_unaligned_readings() {
        let mut history = MetricHistoryStore::new(10, 10).unwrap();

        let first = metric("hp", 1, SensorValue::FanRpm(2700));

        let second = metric("hp", 2, SensorValue::FanRpm(0));

        let cpu = metric("k10temp", 1, SensorValue::TemperatureCelsius(55.0));

        let first_id = first.id.clone().unwrap();
        let second_id = second.id.clone().unwrap();
        let cpu_id = cpu.id.clone().unwrap();

        history.record(&frame(1, vec![first, cpu]));

        history.record(&frame(2, vec![second]));

        let observation = observe_fan_pair(&history, &first_id, &second_id, &cpu_id).unwrap();

        assert_eq!(observation.matched_samples, 0);
        assert_eq!(observation.first_only, 0);
    }

    #[test]
    fn excludes_duplicate_timestamps() {
        let mut history = MetricHistoryStore::new(10, 10).unwrap();

        let fan = metric("hp", 1, SensorValue::FanRpm(2700));

        let id = fan.id.clone().unwrap();

        history.record(&frame(1, vec![fan.clone()]));
        history.record(&frame(1, vec![fan]));

        let index = timestamp_index(history.get(&id).unwrap());

        assert_eq!(index.len(), 1);
        assert!(index.values().all(Option::is_none));
    }
}
