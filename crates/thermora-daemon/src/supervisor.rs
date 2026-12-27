use std::{any::Any, thread::JoinHandle, time::Duration};

use thiserror::Error;
use tokio::time::{Instant, sleep_until};

use crate::{state::StateError, worker::WorkerStats};

pub const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

const JOIN_POLL_INTERVAL: Duration = Duration::from_millis(25);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShutdownCause {
    Requested,
    UnexpectedWorkerExit,
    StaleTelemetry,
}

#[derive(Debug, Error)]
pub enum SupervisionError {
    #[error("Worker exited unexpectedly")]
    UnexpectedWorkerExit,

    #[error("Telemetry stopped updating")]
    StaleTelemetry,

    #[error("Worker execution failed: {0}")]
    WorkerFailed(#[from] StateError),

    #[error("Worker panicked: {0}")]
    WorkerPanicked(String),

    #[error("Worker did not terminate within {0:?}")]
    ShutdownTimeout(Duration),
}

impl ShutdownCause {
    pub fn verify(self) -> Result<(), SupervisionError> {
        match self {
            Self::Requested => Ok(()),

            Self::UnexpectedWorkerExit => Err(SupervisionError::UnexpectedWorkerExit),

            Self::StaleTelemetry => Err(SupervisionError::StaleTelemetry),
        }
    }
}

pub async fn wait_for_worker(
    worker: JoinHandle<Result<WorkerStats, StateError>>,
    timeout: Duration,
) -> Result<WorkerStats, SupervisionError> {
    let started_at = Instant::now();

    loop {
        if worker.is_finished() {
            return match worker.join() {
                Ok(Ok(stats)) => Ok(stats),

                Ok(Err(err)) => Err(SupervisionError::WorkerFailed(err)),

                Err(payload) => Err(SupervisionError::WorkerPanicked(panic_message(
                    payload.as_ref(),
                ))),
            };
        }

        let elapsed = started_at.elapsed();

        if elapsed >= timeout {
            return Err(SupervisionError::ShutdownTimeout(timeout));
        }

        let remaining = timeout.saturating_sub(elapsed);

        let delay = remaining.min(JOIN_POLL_INTERVAL);

        sleep_until(Instant::now() + delay).await;
    }
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else {
        "Unknown panic payload".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::{sync::mpsc, thread};

    #[test]
    fn accepts_requested_shutdown() {
        assert!(ShutdownCause::Requested.verify().is_ok());
    }

    #[test]
    fn rejects_unexpected_worker_exit() {
        assert!(matches!(
            ShutdownCause::UnexpectedWorkerExit.verify(),
            Err(SupervisionError::UnexpectedWorkerExit)
        ));
    }

    #[test]
    fn rejects_shutdown_caused_by_stale_telemetry() {
        assert!(matches!(
            ShutdownCause::StaleTelemetry.verify(),
            Err(SupervisionError::StaleTelemetry)
        ));
    }

    #[tokio::test]
    async fn joins_completed_worker() {
        let worker = thread::spawn(|| {
            Ok(WorkerStats {
                frames_collected: 10,
                overruns: 1,
            })
        });

        let stats = wait_for_worker(worker, SHUTDOWN_TIMEOUT).await.unwrap();

        assert_eq!(stats.frames_collected, 10);
        assert_eq!(stats.overruns, 1);
    }

    #[tokio::test]
    async fn preserves_worker_execution_failure() {
        let worker = thread::spawn(|| Err(StateError::Poisoned));

        let result = wait_for_worker(worker, SHUTDOWN_TIMEOUT).await;

        assert!(matches!(
            result,
            Err(SupervisionError::WorkerFailed(StateError::Poisoned))
        ));
    }

    #[tokio::test]
    async fn detects_worker_panic() {
        let worker = thread::spawn(|| -> Result<WorkerStats, StateError> {
            panic!("simulated worker panic");
        });

        let result = wait_for_worker(worker, SHUTDOWN_TIMEOUT).await;

        match result {
            Err(SupervisionError::WorkerPanicked(message)) => {
                assert_eq!(message, "simulated worker panic");
            }

            other => {
                panic!("Unexpected result: {other:?}");
            }
        }
    }

    #[tokio::test]
    async fn detects_worker_shutdown_timeout() {
        let (release_tx, release_rx) = mpsc::channel::<()>();

        let worker = thread::spawn(move || {
            let _ = release_rx.recv();

            Ok(WorkerStats::default())
        });

        let result = wait_for_worker(worker, Duration::ZERO).await;

        // Release the simulated blocked worker.
        drop(release_tx);

        assert!(matches!(
            result,
            Err(SupervisionError::ShutdownTimeout(Duration::ZERO))
        ));
    }

    #[tokio::test]
    async fn waits_for_cooperative_worker_shutdown() {
        let (shutdown_tx, shutdown_rx) = mpsc::channel::<()>();

        let worker = thread::spawn(move || {
            let _ = shutdown_rx.recv();

            Ok(WorkerStats {
                frames_collected: 5,
                overruns: 0,
            })
        });

        shutdown_tx.send(()).unwrap();

        let result = wait_for_worker(worker, SHUTDOWN_TIMEOUT).await.unwrap();

        assert_eq!(result.frames_collected, 5);
    }
}
