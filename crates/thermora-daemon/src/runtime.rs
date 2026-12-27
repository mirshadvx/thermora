use std::{
    future::Future,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use thiserror::Error;

use tokio::{sync::watch, time::MissedTickBehavior};

use thermora_core::engine::TelemetryProvider;

use crate::{
    config::DaemonConfig,
    health::{HealthIssue, HealthMonitor, HealthStatus},
    state::{SharedState, StateError, StateSnapshot},
    supervisor::{SHUTDOWN_TIMEOUT, ShutdownCause, SupervisionError, wait_for_worker},
    worker::{WorkerConfig, WorkerStats, run_worker},
};

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("Invalid telemetry worker configuration")]
    InvalidWorkerConfig,

    #[error("Unable to create telemetry worker: {0}")]
    WorkerSpawn(#[source] std::io::Error),

    #[error(transparent)]
    State(#[from] StateError),

    #[error(transparent)]
    Supervision(#[from] SupervisionError),
}

pub async fn run_runtime<F, P, S>(
    settings: &DaemonConfig,
    state: &SharedState,
    create_provider: F,
    shutdown: S,
) -> Result<WorkerStats, RuntimeError>
where
    F: FnOnce() -> P + Send + 'static,
    P: TelemetryProvider,
    S: Future<Output = ()>,
{
    let worker_config =
        WorkerConfig::new(settings.sampling_interval()).ok_or(RuntimeError::InvalidWorkerConfig)?;

    let health_monitor = HealthMonitor::new(state.started_at(), settings);

    let mut heartbeat = tokio::time::interval(Duration::from_secs(1));

    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);

    let mut last_health: Option<(HealthStatus, Vec<HealthIssue>)> = None;

    let (shutdown_tx, shutdown_rx) = mpsc::channel();

    let (output, mut telemetry_rx) = watch::channel::<Option<Arc<StateSnapshot>>>(None);

    let worker_state = state.clone();

    tracing::info!(
        heartbeat_interval = ?Duration::from_secs(1),
        stale_after = ?health_monitor.stale_after(),
        "Runtime health monitor initialized"
    );

    let worker = thread::Builder::new()
        .name("thermora-telemetry".into())
        .spawn(move || {
            let mut provider = create_provider();

            run_worker(
                &mut provider,
                worker_config,
                shutdown_rx,
                output,
                &worker_state,
            )
        })
        .map_err(RuntimeError::WorkerSpawn)?;

    tracing::info!("Telemetry worker started");

    tokio::pin!(shutdown);

    let loop_result: Result<ShutdownCause, StateError> = loop {
        tokio::select! {
            _ = &mut shutdown => {
                break Ok(ShutdownCause::Requested);
            }

            changed = telemetry_rx.changed() => {
                if changed.is_err() {
                    tracing::error!(
                        "Telemetry publication channel closed"
                    );

                    break Ok(
                        ShutdownCause::UnexpectedWorkerExit
                    );
                }

                let snapshot =
                    telemetry_rx.borrow_and_update().clone();

                if let Some(snapshot) = snapshot {
                    log_telemetry(&snapshot);
                }
            }

            _ = heartbeat.tick() => {
                if worker.is_finished() {
                    tracing::error!(
                        "Telemetry worker terminated unexpectedly"
                    );

                    break Ok(
                        ShutdownCause::UnexpectedWorkerExit
                    );
                }

                let snapshot = match state.latest() {
                    Ok(snapshot) => snapshot,

                    Err(err) => {
                        tracing::error!(
                            error = %err,
                            "Unable to read shared state"
                        );

                        break Err(err);
                    }
                };

                let report = health_monitor.check(
                    Instant::now(),
                    snapshot.as_deref(),
                );

                let changed = last_health
                    .as_ref()
                    .is_none_or(|(status, issues)| {
                        *status != report.status
                            || issues != &report.issues
                    });

                if changed {
                    match report.status {
                        HealthStatus::Starting
                        | HealthStatus::Healthy => {
                            tracing::info!(
                                status = ?report.status,
                                issues = ?report.issues,
                                frames = report.frames_collected,
                                telemetry_age = ?report.telemetry_age,
                                "Runtime health changed"
                            );
                        }

                        HealthStatus::Degraded
                        | HealthStatus::Stale => {
                            tracing::warn!(
                                status = ?report.status,
                                issues = ?report.issues,
                                frames = report.frames_collected,
                                telemetry_age = ?report.telemetry_age,
                                "Runtime health changed"
                            );
                        }
                    }

                    last_health = Some((
                        report.status,
                        report.issues.clone(),
                    ));
                }

                tracing::debug!(
                    status = ?report.status,
                    frames = report.frames_collected,
                    telemetry_age = ?report.telemetry_age,
                    "Health heartbeat"
                );

                let stale =
                    report.status == HealthStatus::Stale;

                if let Err(err) = state.publish_health(report) {
                    tracing::error!(
                        error = %err,
                        "Unable to publish health report"
                    );

                    break Err(err);
                }

                if stale {
                    tracing::error!(
                        "Telemetry freshness deadline exceeded"
                    );

                    break Ok(ShutdownCause::StaleTelemetry);
                }
            }
        }
    };

    tracing::info!("Stopping telemetry worker");

    let _ = shutdown_tx.send(());

    let stats = match wait_for_worker(worker, SHUTDOWN_TIMEOUT).await {
        Ok(stats) => stats,

        Err(err) => {
            tracing::error!(
                error = %err,
                "Telemetry worker shutdown failed"
            );

            return Err(err.into());
        }
    };

    tracing::info!(
        frames_collected = stats.frames_collected,
        overruns = stats.overruns,
        uptime = ?state.uptime(),
        "Telemetry worker stopped"
    );

    let cause = loop_result?;

    cause.verify()?;

    Ok(stats)
}

fn log_telemetry(snapshot: &StateSnapshot) {
    let frame = &snapshot.frame;

    let collection_ms = (frame.collection_duration.as_secs_f64() * 100_000.0).round() / 100.0;

    tracing::info!(
        sample = snapshot.worker_stats.frames_collected,
        metrics = frame.metrics.len(),
        tracked_metrics = snapshot.tracked_metrics,
        hwmon = ?frame.hwmon_status,
        nvidia = ?frame.nvidia_status,
        collection_ms,
        warnings = frame.warnings.len(),
        unidentified = snapshot.ingest.unidentified,
        duplicate_metrics = snapshot.ingest.duplicates,
        history_capacity_rejected =
            snapshot.ingest.capacity_rejected,
        "Telemetry collected"
    );
}
