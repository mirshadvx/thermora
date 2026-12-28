use std::time::{Duration, Instant};

use thermora_daemon::{
    config::DaemonConfig,
    health::{HealthReport, HealthStatus},
    ipc::serve_session_bus,
    state::SharedState,
};

use thermora_ipc::{API_VERSION, ThermoraProxy};

#[tokio::test]
#[ignore = "Requires an isolated D-Bus session"]
async fn serves_read_only_dbus_contract() {
    tokio::time::timeout(Duration::from_secs(15), async {
        let config = DaemonConfig::default();

        let state = SharedState::new(&config).unwrap();

        let _server = serve_session_bus(state.clone()).await.unwrap();

        let client = zbus::Connection::session().await.unwrap();

        let proxy = ThermoraProxy::new(&client).await.unwrap();

        let response = proxy.ping().await.unwrap();

        assert_eq!(response, "pong");

        let version = proxy.get_api_version().await.unwrap();

        assert_eq!(version, API_VERSION);

        let status = proxy.get_status().await.unwrap();

        assert_eq!(status, ("starting".to_owned(), 0, false));

        state
            .publish_health(HealthReport {
                status: HealthStatus::Healthy,
                checked_at: Instant::now(),
                telemetry_age: Some(Duration::ZERO),
                frames_collected: 10,
                issues: Vec::new(),
            })
            .unwrap();

        let status = proxy.get_status().await.unwrap();

        assert_eq!(status, ("healthy".to_owned(), 10, false));

        // Verify that a second service cannot take
        // ownership of the already registered name.
        let duplicate = serve_session_bus(state.clone()).await;

        assert!(duplicate.is_err());

        assert_eq!(proxy.ping().await.unwrap(), "pong");
    })
    .await
    .expect("D-Bus integration test timed out");
}
