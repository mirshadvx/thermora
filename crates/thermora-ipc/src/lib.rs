pub const SERVICE_NAME: &str = "io.github.mirshadvx.Thermora";

pub const OBJECT_PATH: &str = "/io/github/mirshadvx/Thermora";

pub const INTERFACE_NAME: &str = "io.github.mirshadvx.Thermora1";

pub const API_VERSION: u32 = 1;

#[zbus::proxy(
    interface = "io.github.mirshadvx.Thermora1",
    default_service = "io.github.mirshadvx.Thermora",
    default_path = "/io/github/mirshadvx/Thermora"
)]
pub trait Thermora {
    fn get_history(&self, metric_id: &str, limit: u32) -> zbus::Result<Vec<HistoryPointDto>>;

    fn get_telemetry(&self) -> zbus::Result<(TelemetryDto,)>;

    fn ping(&self) -> zbus::Result<String>;

    fn get_api_version(&self) -> zbus::Result<u32>;

    /// Returns:
    /// - Health status
    /// - Frame count at the last health evaluation
    /// - Whether hardware control is enabled
    fn get_status(&self) -> zbus::Result<(String, u64, bool)>;
}

pub mod models;
pub use models::{BackendDto, MetricDto, TelemetryDto};

pub use models::HistoryPointDto;
