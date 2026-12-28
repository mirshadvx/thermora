use std::{
    path::PathBuf,
    time::{Duration, SystemTime},
};

use thermora_core::{
    BackendStatus, MetricId, MetricKind, MetricReading, SensorValue, TelemetryFrame,
    TelemetrySource, engine::TelemetryProvider,
};

use thermora_daemon::{
    config::DaemonConfig, ipc::serve_session_bus, runtime::run_runtime, state::SharedState,
};

use thermora_ipc::ThermoraProxy;

struct FixtureProvider;

impl TelemetryProvider for FixtureProvider {
    fn collect(&mut self) -> TelemetryFrame {
        TelemetryFrame {
            sampled_at: SystemTime::now(),
            collection_duration: Duration::from_millis(5),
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
}

#[tokio::test]
#[ignore = "Requires an isolated D-Bus session"]
async fn serves_telemetry_and_bounded_history() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let config = DaemonConfig::default();
        let state = SharedState::new(&config).unwrap();

        let _server = serve_session_bus(state.clone()).await.unwrap();

        let connection = zbus::Connection::session().await.unwrap();

        let proxy = ThermoraProxy::new(&connection).await.unwrap();

        assert!(proxy.get_telemetry().await.is_err());

        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();

        let runtime = run_runtime(&config, &state, || FixtureProvider, async {
            let _ = stop_rx.await;
        });

        let client_checks = async {
            loop {
                if state
                    .latest()
                    .unwrap()
                    .is_some_and(|snapshot| snapshot.worker_stats.frames_collected >= 2)
                {
                    break;
                }

                tokio::time::sleep(Duration::from_millis(10)).await;
            }

            let (telemetry,) = proxy.get_telemetry().await.unwrap();

            assert!(telemetry.sequence >= 2);

            let fan = &telemetry.metrics[0];

            assert!(fan.available);
            assert_eq!(fan.value, 0.0);
            assert!(!fan.id.is_empty());

            let history = proxy.get_history(&fan.id, 10).await.unwrap();

            assert!(history.len() >= 2);

            assert!(
                history
                    .iter()
                    .all(|point| { point.status == "available" && point.value == 0.0 })
            );

            let latest = proxy.get_history(&fan.id, 1).await.unwrap();

            assert_eq!(latest.len(), 1);

            assert!(proxy.get_history(&fan.id, 0).await.is_err());

            assert!(proxy.get_history(&fan.id, 601).await.is_err());

            assert!(proxy.get_history("unknown", 10).await.is_err());

            stop_tx.send(()).unwrap();
        };

        let (result, ()) = tokio::join!(runtime, client_checks);

        result.unwrap();
    })
    .await
    .expect("IPC integration test timed out");
}
