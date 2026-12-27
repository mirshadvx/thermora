use std::time::{Duration, Instant};

use thermora_core::BackendStatus;

use crate::{config::DaemonConfig, state::StateSnapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthStatus {
    Starting,
    Healthy,
    Degraded,
    Stale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthIssue {
    NoTelemetry,
    StaleTelemetry,
    HwmonUnavailable,
    NvidiaUnavailable,
    NoMetrics,
    MetricReadFailed,
    SlowCollection,
    TelemetryWarnings,
    UnidentifiedMetrics,
    DuplicateMetrics,
    HistoryCapacityExceeded,
}

#[derive(Debug, Clone)]
pub struct HealthReport {
    pub status: HealthStatus,
    pub checked_at: Instant,
    pub telemetry_age: Option<Duration>,
    pub frames_collected: u64,
    pub issues: Vec<HealthIssue>,
}

pub struct HealthMonitor {
    started_at: Instant,
    sampling_interval: Duration,
    stale_after: Duration,
    nvidia_enabled: bool,
}

impl HealthMonitor {
    pub fn new(started_at: Instant, config: &DaemonConfig) -> Self {
        let sampling_interval = config.sampling_interval();

        Self {
            started_at,
            sampling_interval,
            stale_after: sampling_interval * 3 + Duration::from_secs(1),
            nvidia_enabled: config.nvidia_enabled(),
        }
    }

    pub fn stale_after(&self) -> Duration {
        self.stale_after
    }

    pub fn check(&self, now: Instant, snapshot: Option<&StateSnapshot>) -> HealthReport {
        let Some(snapshot) = snapshot else {
            let elapsed = now.saturating_duration_since(self.started_at);

            let status = if elapsed >= self.stale_after {
                HealthStatus::Stale
            } else {
                HealthStatus::Starting
            };

            return HealthReport {
                status,
                checked_at: now,
                telemetry_age: None,
                frames_collected: 0,
                issues: vec![HealthIssue::NoTelemetry],
            };
        };

        let frame = &snapshot.frame;

        let age = now.saturating_duration_since(snapshot.received_at);

        let mut issues = Vec::new();

        if age >= self.stale_after {
            issues.push(HealthIssue::StaleTelemetry);
        }

        if !matches!(&frame.hwmon_status, BackendStatus::Ready) {
            issues.push(HealthIssue::HwmonUnavailable);
        }

        if self.nvidia_enabled && !matches!(&frame.nvidia_status, BackendStatus::Ready) {
            issues.push(HealthIssue::NvidiaUnavailable);
        }

        if frame.metrics.is_empty() {
            issues.push(HealthIssue::NoMetrics);
        }

        if frame.metrics.iter().any(|metric| metric.value.is_err()) {
            issues.push(HealthIssue::MetricReadFailed);
        }

        if frame.collection_duration >= self.sampling_interval {
            issues.push(HealthIssue::SlowCollection);
        }

        if !frame.warnings.is_empty() {
            issues.push(HealthIssue::TelemetryWarnings);
        }

        if snapshot.ingest.unidentified > 0 {
            issues.push(HealthIssue::UnidentifiedMetrics);
        }

        if snapshot.ingest.duplicates > 0 {
            issues.push(HealthIssue::DuplicateMetrics);
        }

        if snapshot.ingest.capacity_rejected > 0 {
            issues.push(HealthIssue::HistoryCapacityExceeded);
        }

        let status = if age >= self.stale_after {
            HealthStatus::Stale
        } else if issues.is_empty() {
            HealthStatus::Healthy
        } else {
            HealthStatus::Degraded
        };

        HealthReport {
            status,
            checked_at: now,
            telemetry_age: Some(age),
            frames_collected: snapshot.worker_stats.frames_collected,
            issues,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::{path::PathBuf, time::SystemTime};

    use thermora_core::{
        MetricId, MetricKind, MetricReading, SensorValue, TelemetryFrame, TelemetrySource,
    };

    use crate::{state::SharedState, worker::WorkerStats};

    fn healthy_frame() -> TelemetryFrame {
        TelemetryFrame {
            sampled_at: SystemTime::now(),
            collection_duration: Duration::from_millis(10),

            hwmon_status: BackendStatus::Ready,
            nvidia_status: BackendStatus::Disabled,

            metrics: vec![MetricReading {
                id: Some(MetricId::Hwmon {
                    location: PathBuf::from("/sys/devices/platform/hp-wmi"),
                    driver: "hp".into(),
                    kind: MetricKind::FanSpeed,
                    channel: 2,
                }),
                source: TelemetrySource::Hwmon,
                device_name: "hp".into(),
                label: "Fan 2".into(),
                kind: MetricKind::FanSpeed,
                value: Ok(SensorValue::FanRpm(0)),
            }],

            warnings: Vec::new(),
        }
    }

    #[test]
    fn starts_without_telemetry() {
        let config = DaemonConfig::default();
        let start = Instant::now();

        let monitor = HealthMonitor::new(start, &config);

        let report = monitor.check(start, None);

        assert_eq!(report.status, HealthStatus::Starting);
        assert_eq!(report.telemetry_age, None);

        assert!(report.issues.contains(&HealthIssue::NoTelemetry));
    }

    #[test]
    fn detects_missing_initial_telemetry() {
        let config = DaemonConfig::default();
        let start = Instant::now();

        let monitor = HealthMonitor::new(start, &config);

        let report = monitor.check(start + monitor.stale_after(), None);

        assert_eq!(report.status, HealthStatus::Stale);
    }

    #[test]
    fn accepts_zero_rpm_as_healthy_telemetry() {
        let config = DaemonConfig::default();
        let state = SharedState::new(&config).unwrap();

        let monitor = HealthMonitor::new(state.started_at(), &config);

        let snapshot = state
            .record_frame(
                healthy_frame(),
                WorkerStats {
                    frames_collected: 1,
                    overruns: 0,
                },
            )
            .unwrap();

        let report = monitor.check(snapshot.received_at, Some(&snapshot));

        assert_eq!(report.status, HealthStatus::Healthy);
        assert!(report.issues.is_empty());
    }

    #[test]
    fn detects_stale_telemetry() {
        let config = DaemonConfig::default();
        let state = SharedState::new(&config).unwrap();

        let monitor = HealthMonitor::new(state.started_at(), &config);

        let snapshot = state
            .record_frame(healthy_frame(), WorkerStats::default())
            .unwrap();

        let report = monitor.check(
            snapshot.received_at + monitor.stale_after(),
            Some(&snapshot),
        );

        assert_eq!(report.status, HealthStatus::Stale);

        assert!(report.issues.contains(&HealthIssue::StaleTelemetry));
    }

    #[test]
    fn detects_hwmon_failure() {
        let config = DaemonConfig::default();
        let state = SharedState::new(&config).unwrap();

        let monitor = HealthMonitor::new(state.started_at(), &config);

        let mut frame = healthy_frame();

        frame.hwmon_status = BackendStatus::Failed("backend unavailable".into());

        let snapshot = state.record_frame(frame, WorkerStats::default()).unwrap();

        let report = monitor.check(snapshot.received_at, Some(&snapshot));

        assert_eq!(report.status, HealthStatus::Degraded);

        assert!(report.issues.contains(&HealthIssue::HwmonUnavailable));
    }

    #[test]
    fn detects_failed_metric_reading() {
        let config = DaemonConfig::default();
        let state = SharedState::new(&config).unwrap();

        let monitor = HealthMonitor::new(state.started_at(), &config);

        let mut frame = healthy_frame();

        frame.metrics[0].value = Err("sensor read failed".into());

        let snapshot = state.record_frame(frame, WorkerStats::default()).unwrap();

        let report = monitor.check(snapshot.received_at, Some(&snapshot));

        assert_eq!(report.status, HealthStatus::Degraded);

        assert!(report.issues.contains(&HealthIssue::MetricReadFailed));
    }

    #[test]
    fn detects_slow_collection() {
        let config = DaemonConfig::default();
        let state = SharedState::new(&config).unwrap();

        let monitor = HealthMonitor::new(state.started_at(), &config);

        let mut frame = healthy_frame();

        frame.collection_duration = config.sampling_interval() + Duration::from_secs(1);

        let snapshot = state.record_frame(frame, WorkerStats::default()).unwrap();

        let report = monitor.check(snapshot.received_at, Some(&snapshot));

        assert_eq!(report.status, HealthStatus::Degraded);

        assert!(report.issues.contains(&HealthIssue::SlowCollection));
    }

    #[test]
    fn publishes_health_to_shared_state() {
        let config = DaemonConfig::default();
        let state = SharedState::new(&config).unwrap();

        let monitor = HealthMonitor::new(state.started_at(), &config);

        let report = monitor.check(state.started_at(), None);

        state.publish_health(report).unwrap();

        let shared = state.clone();

        let health = shared.health().unwrap().unwrap();

        assert_eq!(health.status, HealthStatus::Starting);
    }
}
