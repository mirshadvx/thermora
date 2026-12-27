use std::collections::{HashMap, HashSet};
use std::time::SystemTime;

use crate::{History, MetricId, MetricKind, SensorValue, TelemetryFrame, TelemetrySource};

#[derive(Debug, Clone, PartialEq)]
pub enum PointValue {
    Reading(SensorValue),
    Unavailable(String),
    Missing,
}

#[derive(Debug, Clone)]
pub struct MetricPoint {
    pub sampled_at: SystemTime,
    pub value: PointValue,
}

#[derive(Debug)]
pub struct MetricTimeline {
    pub source: TelemetrySource,
    pub device_name: String,
    pub label: String,
    pub kind: MetricKind,
    points: History<MetricPoint>,
}

impl MetricTimeline {
    pub fn points(&self) -> &History<MetricPoint> {
        &self.points
    }
}

#[derive(Debug, Default)]
pub struct IngestReport {
    pub unidentified: usize,
    pub duplicates: usize,
    pub capacity_rejected: usize,
}

#[derive(Debug)]
pub struct MetricHistoryStore {
    timelines: HashMap<MetricId, MetricTimeline>,
    points_per_metric: usize,
    max_metrics: usize,
}
impl MetricHistoryStore {
    pub fn new(points_per_metric: usize, max_metrics: usize) -> Option<Self> {
        if points_per_metric == 0 || max_metrics == 0 {
            return None;
        }

        Some(Self {
            timelines: HashMap::new(),
            points_per_metric,
            max_metrics,
        })
    }

    pub fn get(&self, id: &MetricId) -> Option<&MetricTimeline> {
        self.timelines.get(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&MetricId, &MetricTimeline)> {
        self.timelines.iter()
    }

    pub fn len(&self) -> usize {
        self.timelines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.timelines.is_empty()
    }

    pub fn record(&mut self, frame: &TelemetryFrame) -> IngestReport {
        let mut report = IngestReport::default();

        let mut counts = HashMap::new();

        for metric in &frame.metrics {
            if let Some(id) = &metric.id {
                *counts.entry(id.clone()).or_insert(0usize) += 1;
            }
        }

        let mut seen = HashSet::new();

        for metric in &frame.metrics {
            let Some(id) = &metric.id else {
                report.unidentified += 1;
                continue;
            };

            if counts.get(id).copied().unwrap_or(0) > 1 {
                report.duplicates += 1;
                continue;
            }

            if !self.timelines.contains_key(id) && self.timelines.len() >= self.max_metrics {
                report.capacity_rejected += 1;
                continue;
            }

            let capacity = self.points_per_metric;

            let timeline = self
                .timelines
                .entry(id.clone())
                .or_insert_with(|| MetricTimeline {
                    source: metric.source,
                    device_name: metric.device_name.clone(),
                    label: metric.label.clone(),
                    kind: metric.kind,
                    points: History::new(capacity).expect("Validated history capacity"),
                });

            let value = match &metric.value {
                Ok(value) => PointValue::Reading(*value),

                Err(err) => PointValue::Unavailable(err.clone()),
            };

            let _ = timeline.points.push(MetricPoint {
                sampled_at: frame.sampled_at,
                value,
            });

            seen.insert(id.clone());
        }

        for (id, timeline) in &mut self.timelines {
            if !seen.contains(id) {
                let _ = timeline.points.push(MetricPoint {
                    sampled_at: frame.sampled_at,
                    value: PointValue::Missing,
                });
            }
        }

        report
    }
}

#[derive(Debug, Default)]
pub struct MetricSummary {
    pub valid: usize,
    pub unavailable: usize,
    pub missing: usize,
    pub zero_rpm: usize,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub average: Option<f64>,
}

impl MetricTimeline {
    pub fn summary(&self) -> MetricSummary {
        let mut summary = MetricSummary::default();

        let mut total = 0.0;

        for point in self.points.iter() {
            let number = match (&self.kind, &point.value) {
                (
                    MetricKind::Temperature,
                    PointValue::Reading(SensorValue::TemperatureCelsius(temp)),
                ) if temp.is_finite() => *temp,

                (MetricKind::FanSpeed, PointValue::Reading(SensorValue::FanRpm(rpm))) => {
                    if *rpm == 0 {
                        summary.zero_rpm += 1;
                    }

                    f64::from(*rpm)
                }

                (_, PointValue::Missing) => {
                    summary.missing += 1;
                    continue;
                }

                _ => {
                    summary.unavailable += 1;
                    continue;
                }
            };

            summary.valid += 1;

            total += number;

            summary.minimum = Some(
                summary
                    .minimum
                    .map_or(number, |current| current.min(number)),
            );

            summary.maximum = Some(
                summary
                    .maximum
                    .map_or(number, |current| current.max(number)),
            );
        }

        if summary.valid > 0 {
            summary.average = Some(total / summary.valid as f64);
        }

        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::PathBuf;
    use std::time::Duration;

    use crate::{BackendStatus, MetricReading};

    fn fan(channel: u32, value: Result<SensorValue, String>) -> MetricReading {
        MetricReading {
            id: Some(MetricId::Hwmon {
                location: PathBuf::from("/sys/devices/platform/hp-wmi"),
                driver: "hp".to_string(),
                kind: MetricKind::FanSpeed,
                channel,
            }),

            source: TelemetrySource::Hwmon,
            device_name: "hp".to_string(),
            label: format!("Fan {channel}"),
            kind: MetricKind::FanSpeed,
            value,
        }
    }

    fn frame(metrics: Vec<MetricReading>) -> TelemetryFrame {
        TelemetryFrame {
            sampled_at: SystemTime::now(),
            collection_duration: Duration::ZERO,
            hwmon_status: BackendStatus::Ready,
            nvidia_status: BackendStatus::Disabled,
            metrics,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn rejects_invalid_capacity() {
        assert!(MetricHistoryStore::new(0, 10).is_none());

        assert!(MetricHistoryStore::new(10, 0).is_none());
    }

    #[test]
    fn maintains_independent_bounded_timelines() {
        let mut store = MetricHistoryStore::new(2, 10).unwrap();

        for rpm in [1000, 2000, 3000] {
            store.record(&frame(vec![
                fan(1, Ok(SensorValue::FanRpm(rpm))),
                fan(2, Ok(SensorValue::FanRpm(0))),
            ]));
        }

        assert_eq!(store.len(), 2);

        let id = fan(1, Ok(SensorValue::FanRpm(0))).id.unwrap();

        let timeline = store.get(&id).unwrap();

        assert_eq!(timeline.points().len(), 2);

        let summary = timeline.summary();

        assert_eq!(summary.minimum, Some(2000.0));
        assert_eq!(summary.maximum, Some(3000.0));
        assert_eq!(summary.average, Some(2500.0));
    }

    #[test]
    fn preserves_zero_rpm_and_missing_readings() {
        let mut store = MetricHistoryStore::new(10, 10).unwrap();

        store.record(&frame(vec![fan(2, Ok(SensorValue::FanRpm(0)))]));

        store.record(&frame(vec![fan(2, Err("Read failed".to_string()))]));

        store.record(&frame(Vec::new()));

        let id = fan(2, Ok(SensorValue::FanRpm(0))).id.unwrap();

        let summary = store.get(&id).unwrap().summary();

        assert_eq!(summary.valid, 1);
        assert_eq!(summary.zero_rpm, 1);
        assert_eq!(summary.unavailable, 1);
        assert_eq!(summary.missing, 1);
        assert_eq!(summary.average, Some(0.0));
    }

    #[test]
    fn skips_unidentified_metrics() {
        let mut store = MetricHistoryStore::new(10, 10).unwrap();

        let mut metric = fan(1, Ok(SensorValue::FanRpm(2700)));

        metric.id = None;

        let report = store.record(&frame(vec![metric]));

        assert!(store.is_empty());
        assert_eq!(report.unidentified, 1);
    }

    #[test]
    fn rejects_duplicate_ids() {
        let mut store = MetricHistoryStore::new(10, 10).unwrap();

        let report = store.record(&frame(vec![
            fan(1, Ok(SensorValue::FanRpm(2700))),
            fan(1, Ok(SensorValue::FanRpm(2400))),
        ]));

        assert!(store.is_empty());
        assert_eq!(report.duplicates, 2);
    }

    #[test]
    fn limits_number_of_tracked_metrics() {
        let mut store = MetricHistoryStore::new(10, 1).unwrap();

        let report = store.record(&frame(vec![
            fan(1, Ok(SensorValue::FanRpm(2700))),
            fan(2, Ok(SensorValue::FanRpm(0))),
        ]));

        assert_eq!(store.len(), 1);
        assert_eq!(report.capacity_rejected, 1);
    }
}
