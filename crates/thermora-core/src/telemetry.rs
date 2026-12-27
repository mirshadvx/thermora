use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use crate::models::SensorValue;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TelemetrySource {
    Hwmon,
    Nvidia,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MetricKind {
    Temperature,
    FanSpeed,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MetricId {
    Hwmon {
        location: PathBuf,
        driver: String,
        kind: MetricKind,
        channel: u32,
    },

    Nvidia {
        uuid: String,
        kind: MetricKind,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendStatus {
    Disabled,
    Ready,
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct MetricReading {
    pub id: Option<MetricId>,
    pub source: TelemetrySource,
    pub device_name: String,
    pub label: String,
    pub kind: MetricKind,
    pub value: Result<SensorValue, String>,
}

#[derive(Debug, Clone)]
pub struct TelemetryFrame {
    pub sampled_at: SystemTime,
    pub collection_duration: Duration,
    pub hwmon_status: BackendStatus,
    pub nvidia_status: BackendStatus,
    pub metrics: Vec<MetricReading>,
    pub warnings: Vec<String>,
}
