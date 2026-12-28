use std::{
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};

use thiserror::Error;

use thermora_core::{
    MetricId, TelemetryFrame,
    metric_history::{IngestReport, MetricHistoryStore, MetricSummary},
};

use crate::{config::DaemonConfig, health::HealthReport, worker::WorkerStats};

#[derive(Debug, Error)]
pub enum StateError {
    #[error("Invalid history capacity")]
    InvalidHistoryCapacity,

    #[error("Application state lock is poisoned")]
    Poisoned,
}

pub struct StateSnapshot {
    pub frame: Arc<TelemetryFrame>,
    pub worker_stats: WorkerStats,
    pub received_at: Instant,
    pub uptime_at_sample: Duration,
    pub tracked_metrics: usize,
    pub ingest: IngestReport,
}

struct StateInner {
    history: MetricHistoryStore,
    latest: Option<Arc<StateSnapshot>>,
    health: Option<Arc<HealthReport>>,
}

#[derive(Clone)]
pub struct SharedState {
    started_at: Instant,
    inner: Arc<RwLock<StateInner>>,
}

impl SharedState {
    pub fn history_points(
        &self,
        metric_id: &str,
        limit: usize,
    ) -> Result<Option<Vec<thermora_ipc::HistoryPointDto>>, StateError> {
        let state = self.inner.read().map_err(|_| StateError::Poisoned)?;

        let timeline = state
            .history
            .iter()
            .find(|(id, _)| crate::ipc_mapping::encode_metric_id(id) == metric_id)
            .map(|(_, timeline)| timeline);

        let Some(timeline) = timeline else {
            return Ok(None);
        };

        let mut points = Vec::new();

        for point in timeline.points().iter() {
            points.push(point);
        }

        let start = points.len().saturating_sub(limit.min(600));

        let result = points[start..]
            .iter()
            .map(|point| crate::ipc_mapping::map_history_point(point))
            .collect();

        Ok(Some(result))
    }
}

impl SharedState {
    pub fn new(config: &DaemonConfig) -> Result<Self, StateError> {
        let history =
            MetricHistoryStore::new(config.history_points_per_metric(), config.max_metrics())
                .ok_or(StateError::InvalidHistoryCapacity)?;

        Ok(Self {
            started_at: Instant::now(),

            inner: Arc::new(RwLock::new(StateInner {
                history,
                latest: None,
                health: None,
            })),
        })
    }

    pub fn started_at(&self) -> Instant {
        self.started_at
    }

    pub fn uptime(&self) -> Duration {
        self.started_at.elapsed()
    }

    pub fn health(&self) -> Result<Option<Arc<HealthReport>>, StateError> {
        let state = self.inner.read().map_err(|_| StateError::Poisoned)?;

        Ok(state.health.clone())
    }

    pub fn publish_health(&self, report: HealthReport) -> Result<(), StateError> {
        let mut state = self.inner.write().map_err(|_| StateError::Poisoned)?;

        state.health = Some(Arc::new(report));

        Ok(())
    }

    pub fn latest(&self) -> Result<Option<Arc<StateSnapshot>>, StateError> {
        let state = self.inner.read().map_err(|_| StateError::Poisoned)?;

        Ok(state.latest.clone())
    }

    pub fn history_summary(
        &self,
        metric_id: &MetricId,
    ) -> Result<Option<MetricSummary>, StateError> {
        let state = self.inner.read().map_err(|_| StateError::Poisoned)?;

        Ok(state
            .history
            .get(metric_id)
            .map(|timeline| timeline.summary()))
    }
}

impl SharedState {
    pub(crate) fn record_frame(
        &self,
        frame: TelemetryFrame,
        stats: WorkerStats,
    ) -> Result<Arc<StateSnapshot>, StateError> {
        let received_at = Instant::now();

        let mut state = self.inner.write().map_err(|_| StateError::Poisoned)?;

        let ingest = state.history.record(&frame);

        let snapshot = Arc::new(StateSnapshot {
            frame: Arc::new(frame),

            worker_stats: stats,

            received_at,

            uptime_at_sample: received_at.duration_since(self.started_at),

            tracked_metrics: state.history.len(),

            ingest,
        });

        state.latest = Some(Arc::clone(&snapshot));

        Ok(snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::{
        path::PathBuf,
        time::{Duration, UNIX_EPOCH},
    };

    use thermora_core::{BackendStatus, MetricKind, MetricReading, SensorValue, TelemetrySource};

    fn metric_id() -> MetricId {
        MetricId::Hwmon {
            location: PathBuf::from("/simulated/fan"),
            driver: String::from("hp"),
            kind: MetricKind::FanSpeed,
            channel: 1,
        }
    }

    fn state(points: usize) -> SharedState {
        let config =
            DaemonConfig::parse_toml(&format!("[history]\npoints_per_metric = {points}")).unwrap();

        SharedState::new(&config).unwrap()
    }

    fn frame(seconds: u64, rpm: Option<u32>) -> TelemetryFrame {
        let mut metrics = Vec::new();

        if let Some(rpm) = rpm {
            metrics.push(MetricReading {
                id: Some(metric_id()),
                source: TelemetrySource::Hwmon,
                device_name: String::from("hp"),
                label: String::from("Fan 1"),
                kind: MetricKind::FanSpeed,
                value: Ok(SensorValue::FanRpm(rpm)),
            });
        }

        TelemetryFrame {
            sampled_at: UNIX_EPOCH + Duration::from_secs(seconds),

            collection_duration: Duration::from_millis(10),

            hwmon_status: BackendStatus::Ready,

            nvidia_status: BackendStatus::Disabled,

            metrics,

            warnings: Vec::new(),
        }
    }

    fn stats(samples: u64) -> WorkerStats {
        WorkerStats {
            frames_collected: samples,
            overruns: 0,
        }
    }

    #[test]
    fn starts_without_telemetry() {
        let state = state(10);

        assert!(state.latest().unwrap().is_none());

        assert!(state.history_summary(&metric_id()).unwrap().is_none());
    }

    #[test]
    fn records_latest_frame_and_history() {
        let state = state(10);

        let snapshot = state.record_frame(frame(1, Some(2700)), stats(1)).unwrap();

        assert_eq!(snapshot.tracked_metrics, 1);

        assert_eq!(snapshot.worker_stats.frames_collected, 1);

        let latest = state.latest().unwrap().unwrap();

        assert!(Arc::ptr_eq(&snapshot, &latest));

        let summary = state.history_summary(&metric_id()).unwrap().unwrap();

        assert_eq!(summary.valid, 1);

        assert_eq!(summary.average, Some(2700.0));
    }

    #[test]
    fn respects_configured_history_capacity() {
        let state = state(2);

        for seconds in 1..=3 {
            state
                .record_frame(frame(seconds, Some(seconds as u32 * 1000)), stats(seconds))
                .unwrap();
        }

        let summary = state.history_summary(&metric_id()).unwrap().unwrap();

        assert_eq!(summary.valid, 2);
        assert_eq!(summary.minimum, Some(2000.0));
        assert_eq!(summary.maximum, Some(3000.0));
    }

    #[test]
    fn preserves_zero_rpm_and_missing_readings() {
        let state = state(10);

        state.record_frame(frame(1, Some(0)), stats(1)).unwrap();

        state.record_frame(frame(2, None), stats(2)).unwrap();

        let summary = state.history_summary(&metric_id()).unwrap().unwrap();

        assert_eq!(summary.valid, 1);
        assert_eq!(summary.zero_rpm, 1);
        assert_eq!(summary.missing, 1);
    }

    #[test]
    fn clones_share_the_same_application_state() {
        let first = state(10);
        let second = first.clone();

        first.record_frame(frame(1, Some(2700)), stats(1)).unwrap();

        let snapshot = second.latest().unwrap().unwrap();

        assert_eq!(snapshot.worker_stats.frames_collected, 1);
    }
}
