use std::{
    future::pending,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, SystemTime},
};

use thermora_core::{
    BackendStatus, MetricId, MetricKind, MetricReading, SensorValue, TelemetryFrame,
    TelemetrySource, engine::TelemetryProvider,
};

use thermora_daemon::{
    config::DaemonConfig,
    health::{HealthIssue, HealthStatus},
    runtime::{RuntimeError, run_runtime},
    state::SharedState,
    supervisor::SupervisionError,
};

const TEST_TIMEOUT: Duration = Duration::from_secs(15);

fn fan_id() -> MetricId {
    MetricId::Hwmon {
        location: PathBuf::from("/sys/devices/platform/hp-wmi"),
        driver: "hp".into(),
        kind: MetricKind::FanSpeed,
        channel: 2,
    }
}

fn healthy_frame() -> TelemetryFrame {
    TelemetryFrame {
        sampled_at: SystemTime::now(),
        collection_duration: Duration::from_millis(5),

        hwmon_status: BackendStatus::Ready,
        nvidia_status: BackendStatus::Disabled,

        metrics: vec![MetricReading {
            id: Some(fan_id()),
            source: TelemetrySource::Hwmon,
            device_name: "hp".into(),
            label: "Fan 2".into(),
            kind: MetricKind::FanSpeed,
            value: Ok(SensorValue::FanRpm(0)),
        }],

        warnings: Vec::new(),
    }
}

struct HealthyProvider;

impl TelemetryProvider for HealthyProvider {
    fn collect(&mut self) -> TelemetryFrame {
        healthy_frame()
    }
}

struct FailedProvider;

impl TelemetryProvider for FailedProvider {
    fn collect(&mut self) -> TelemetryFrame {
        let mut frame = healthy_frame();

        frame.hwmon_status = BackendStatus::Failed("Simulated hwmon failure".into());

        frame.metrics.clear();

        frame
    }
}

struct PanicProvider;

impl TelemetryProvider for PanicProvider {
    fn collect(&mut self) -> TelemetryFrame {
        panic!("Simulated telemetry worker panic");
    }
}

struct StallingProvider {
    calls: usize,
    release: Option<mpsc::Receiver<()>>,
}

impl TelemetryProvider for StallingProvider {
    fn collect(&mut self) -> TelemetryFrame {
        self.calls += 1;

        if self.calls == 2
            && let Some(release) = self.release.take()
        {
            let _ = release.recv();
        }

        healthy_frame()
    }
}

async fn wait_for_health(state: &SharedState, expected: HealthStatus) {
    loop {
        if state
            .health()
            .unwrap()
            .is_some_and(|report| report.status == expected)
        {
            return;
        }

        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn completes_healthy_runtime_lifecycle() {
    let config = DaemonConfig::default();

    let state = SharedState::new(&config).unwrap();

    let result = tokio::time::timeout(
        TEST_TIMEOUT,
        run_runtime(&config, &state, || HealthyProvider, async {
            wait_for_health(&state, HealthStatus::Healthy).await;
        }),
    )
    .await
    .expect("Runtime integration test timed out")
    .expect("Runtime failed unexpectedly");

    assert!(result.frames_collected >= 1);

    let snapshot = state.latest().unwrap().unwrap();

    assert!(!snapshot.frame.metrics.is_empty());

    let report = state.health().unwrap().unwrap();

    assert_eq!(report.status, HealthStatus::Healthy);
    assert!(report.issues.is_empty());
}

#[tokio::test]
async fn records_telemetry_history_during_runtime() {
    let config = DaemonConfig::default();

    let state = SharedState::new(&config).unwrap();

    tokio::time::timeout(
        TEST_TIMEOUT,
        run_runtime(&config, &state, || HealthyProvider, async {
            loop {
                if state
                    .latest()
                    .unwrap()
                    .is_some_and(|snapshot| snapshot.worker_stats.frames_collected >= 3)
                {
                    break;
                }

                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }),
    )
    .await
    .unwrap()
    .unwrap();

    let summary = state.history_summary(&fan_id()).unwrap().unwrap();

    assert!(summary.valid >= 3);
    assert_eq!(summary.zero_rpm, summary.valid);
}

#[tokio::test]
async fn reports_degraded_backend_without_panicking() {
    let config = DaemonConfig::default();

    let state = SharedState::new(&config).unwrap();

    tokio::time::timeout(
        TEST_TIMEOUT,
        run_runtime(&config, &state, || FailedProvider, async {
            wait_for_health(&state, HealthStatus::Degraded).await;
        }),
    )
    .await
    .unwrap()
    .unwrap();

    let report = state.health().unwrap().unwrap();

    assert_eq!(report.status, HealthStatus::Degraded);

    assert!(report.issues.contains(&HealthIssue::HwmonUnavailable));
}

#[tokio::test]
async fn propagates_worker_panic_to_runtime() {
    let config = DaemonConfig::default();

    let state = SharedState::new(&config).unwrap();

    let result = tokio::time::timeout(
        TEST_TIMEOUT,
        run_runtime(&config, &state, || PanicProvider, pending::<()>()),
    )
    .await
    .unwrap();

    assert!(matches!(
        result,
        Err(RuntimeError::Supervision(SupervisionError::WorkerPanicked(
            _
        )))
    ));
}

#[tokio::test]
async fn stops_runtime_when_telemetry_becomes_stale() {
    let config = DaemonConfig::default();

    let state = SharedState::new(&config).unwrap();

    let (release_tx, release_rx) = mpsc::channel();

    let runtime = run_runtime(
        &config,
        &state,
        move || StallingProvider {
            calls: 0,
            release: Some(release_rx),
        },
        pending::<()>(),
    );

    let release_worker = async {
        wait_for_health(&state, HealthStatus::Stale).await;

        let _ = release_tx.send(());
    };

    let (result, ()) = tokio::time::timeout(TEST_TIMEOUT, async {
        tokio::join!(runtime, release_worker,)
    })
    .await
    .expect("Stale telemetry test timed out");

    assert!(matches!(
        result,
        Err(RuntimeError::Supervision(SupervisionError::StaleTelemetry))
    ));

    let report = state.health().unwrap().unwrap();

    assert_eq!(report.status, HealthStatus::Stale);

    assert!(report.issues.contains(&HealthIssue::StaleTelemetry));
}
