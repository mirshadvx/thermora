use thermora_ipc::{API_VERSION, OBJECT_PATH, SERVICE_NAME};

use zbus::{Connection, connection::Builder, fdo};

use crate::{health::HealthStatus, state::SharedState};

pub struct ThermoraService {
    state: SharedState,
}

impl ThermoraService {
    pub fn new(state: SharedState) -> Self {
        Self { state }
    }
}

#[zbus::interface(name = "io.github.mirshadvx.Thermora1")]
impl ThermoraService {
    fn get_history(
        &self,
        metric_id: &str,
        limit: u32,
    ) -> fdo::Result<Vec<thermora_ipc::HistoryPointDto>> {
        if metric_id.is_empty() || metric_id.len() > 4096 {
            return Err(fdo::Error::InvalidArgs("Invalid metric identifier".into()));
        }

        if !(1..=600).contains(&limit) {
            return Err(fdo::Error::InvalidArgs(
                "History limit must be between 1 and 600".into(),
            ));
        }

        self.state
            .history_points(metric_id, limit as usize)
            .map_err(|err| fdo::Error::Failed(err.to_string()))?
            .ok_or_else(|| fdo::Error::InvalidArgs("Unknown metric identifier".into()))
    }

    fn get_telemetry(&self) -> fdo::Result<(thermora_ipc::TelemetryDto,)> {
        let snapshot = self
            .state
            .latest()
            .map_err(|err| fdo::Error::Failed(err.to_string()))?
            .ok_or_else(|| fdo::Error::Failed("Telemetry is not available yet".into()))?;

        Ok((crate::ipc_mapping::map_snapshot(&snapshot),))
    }

    fn ping(&self) -> String {
        "pong".to_owned()
    }

    fn get_api_version(&self) -> u32 {
        API_VERSION
    }

    fn get_status(&self) -> fdo::Result<(String, u64, bool)> {
        let report = self
            .state
            .health()
            .map_err(|err| fdo::Error::Failed(err.to_string()))?;

        let (status, frames) = match report {
            Some(report) => {
                let status = match report.status {
                    HealthStatus::Starting => "starting",
                    HealthStatus::Healthy => "healthy",
                    HealthStatus::Degraded => "degraded",
                    HealthStatus::Stale => "stale",
                };

                (status, report.frames_collected)
            }

            None => ("starting", 0),
        };

        Ok((status.to_owned(), frames, false))
    }
}

pub async fn serve_session_bus(state: SharedState) -> zbus::Result<Connection> {
    Builder::session()
        .name(SERVICE_NAME)
        .allow_name_replacements(false)
        .replace_existing_names(false)
        .serve_at(OBJECT_PATH, ThermoraService::new(state))
        .build()
        .await
}
