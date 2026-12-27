use std::{
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    },
    time::{Duration, Instant},
};

use thermora_core::TelemetryProvider;

use tokio::sync::watch;

use crate::state::{SharedState, StateError, StateSnapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerConfig {
    interval: Duration,
}

impl WorkerConfig {
    pub fn new(interval: Duration) -> Option<Self> {
        if interval.is_zero() {
            return None;
        }

        Some(Self { interval })
    }

    pub fn interval(&self) -> Duration {
        self.interval
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WorkerStats {
    pub frames_collected: u64,
    pub overruns: u64,
}

pub type LatestTelemetry = Option<Arc<StateSnapshot>>;

pub fn run_worker(
    provider: &mut impl TelemetryProvider,
    config: WorkerConfig,
    shutdown: Receiver<()>,
    output: watch::Sender<LatestTelemetry>,
    state: &SharedState,
) -> Result<WorkerStats, StateError> {
    let mut stats = WorkerStats::default();

    loop {
        if !matches!(shutdown.try_recv(), Err(TryRecvError::Empty)) {
            break;
        }

        if output.is_closed() {
            break;
        }

        let started = Instant::now();

        let frame = provider.collect();

        stats.frames_collected += 1;

        if started.elapsed() >= config.interval {
            stats.overruns += 1;
        }

        // Store every frame before notifying consumers.
        let snapshot = state.record_frame(frame, stats)?;

        if output.send(Some(snapshot)).is_err() {
            break;
        }

        let elapsed = started.elapsed();

        let wait = if elapsed >= config.interval {
            config.interval
        } else {
            config.interval - elapsed
        };

        match shutdown.recv_timeout(wait) {
            Ok(()) => break,

            Err(RecvTimeoutError::Disconnected) => {
                break;
            }

            Err(RecvTimeoutError::Timeout) => {
                continue;
            }
        }
    }

    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::{sync::mpsc, thread, time::SystemTime};

    use crate::config::DaemonConfig;
    use thermora_core::BackendStatus;
    use thermora_core::TelemetryFrame;

    struct FakeProvider;

    impl TelemetryProvider for FakeProvider {
        fn collect(&mut self) -> TelemetryFrame {
            TelemetryFrame {
                sampled_at: SystemTime::now(),
                collection_duration: Duration::ZERO,

                hwmon_status: BackendStatus::Ready,
                nvidia_status: BackendStatus::Disabled,

                metrics: Vec::new(),
                warnings: Vec::new(),
            }
        }
    }

    fn config() -> WorkerConfig {
        WorkerConfig::new(Duration::from_secs(5)).unwrap()
    }

    fn state() -> SharedState {
        SharedState::new(&DaemonConfig::default()).unwrap()
    }

    #[test]
    fn rejects_zero_sampling_interval() {
        assert!(WorkerConfig::new(Duration::ZERO).is_none());
    }

    #[test]
    fn stops_before_collecting_when_shutdown_requested() {
        let (shutdown_tx, shutdown_rx) = mpsc::channel();

        let (telemetry_tx, _telemetry_rx) = watch::channel(None);

        shutdown_tx.send(()).unwrap();

        let stats = run_worker(
            &mut FakeProvider,
            config(),
            shutdown_rx,
            telemetry_tx,
            &state(),
        )
        .unwrap();

        assert_eq!(stats.frames_collected, 0);
    }

    #[test]
    fn stops_when_telemetry_consumer_disappears() {
        let (_shutdown_tx, shutdown_rx) = mpsc::channel();

        let (telemetry_tx, telemetry_rx) = watch::channel(None);

        drop(telemetry_rx);

        let stats = run_worker(
            &mut FakeProvider,
            config(),
            shutdown_rx,
            telemetry_tx,
            &state(),
        )
        .unwrap();

        assert_eq!(stats.frames_collected, 0);
    }

    #[tokio::test]
    async fn publishes_telemetry_and_shuts_down() {
        let (shutdown_tx, shutdown_rx) = mpsc::channel();

        let (telemetry_tx, mut telemetry_rx) = watch::channel(None);

        let state = state();

        let worker = thread::spawn(move || {
            run_worker(
                &mut FakeProvider,
                config(),
                shutdown_rx,
                telemetry_tx,
                &state,
            )
        });

        tokio::time::timeout(Duration::from_secs(2), telemetry_rx.changed())
            .await
            .unwrap()
            .unwrap();

        let snapshot = { telemetry_rx.borrow_and_update().clone().unwrap() };

        assert!(matches!(snapshot.frame.hwmon_status, BackendStatus::Ready));

        shutdown_tx.send(()).unwrap();

        let stats = worker.join().unwrap().unwrap();

        assert_eq!(stats.frames_collected, 1);
        assert_eq!(stats.overruns, 0);
    }

    #[test]
    fn records_every_frame_before_watch_publication() {
        use thermora_core::{MetricId, MetricKind, MetricReading, SensorValue, TelemetrySource};

        struct CountingProvider {
            collected: u64,
            stop: mpsc::Sender<()>,
            id: MetricId,
        }

        impl TelemetryProvider for CountingProvider {
            fn collect(&mut self) -> TelemetryFrame {
                self.collected += 1;

                let mut frame = FakeProvider.collect();

                frame.metrics.push(MetricReading {
                    id: Some(self.id.clone()),
                    source: TelemetrySource::Hwmon,
                    device_name: String::from("Simulated CPU"),
                    label: String::from("Temperature"),
                    kind: MetricKind::Temperature,
                    value: Ok(SensorValue::TemperatureCelsius(50.0)),
                });

                if self.collected == 3 {
                    self.stop.send(()).unwrap();
                }

                frame
            }
        }

        let (shutdown_tx, shutdown_rx) = mpsc::channel();

        let (telemetry_tx, mut telemetry_rx) = watch::channel(None);

        let id = MetricId::Hwmon {
            location: "/simulated/cpu".into(),
            driver: String::from("k10temp"),
            kind: MetricKind::Temperature,
            channel: 1,
        };

        let mut provider = CountingProvider {
            collected: 0,
            stop: shutdown_tx,
            id: id.clone(),
        };

        let state = state();

        let stats = run_worker(
            &mut provider,
            WorkerConfig::new(Duration::from_millis(10)).unwrap(),
            shutdown_rx,
            telemetry_tx,
            &state,
        )
        .unwrap();

        assert_eq!(stats.frames_collected, 3);

        // The consumer has not read any intermediate frames.
        let latest = telemetry_rx.borrow_and_update().clone().unwrap();

        assert_eq!(latest.worker_stats.frames_collected, 3);

        let summary = state.history_summary(&id).unwrap().unwrap();

        // All three samples remain in history.
        assert_eq!(summary.valid, 3);
    }
}
