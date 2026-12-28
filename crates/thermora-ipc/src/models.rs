use serde::{Deserialize, Serialize};
use zbus::zvariant::Type;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct BackendDto {
    pub status: String,
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct MetricDto {
    pub id: String,
    pub source: String,
    pub device_name: String,
    pub label: String,
    pub kind: String,
    pub available: bool,
    pub value: f64,
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct TelemetryDto {
    pub sequence: u64,
    pub age_ms: u64,
    pub collection_ms: u64,
    pub hwmon: BackendDto,
    pub nvidia: BackendDto,
    pub metrics: Vec<MetricDto>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct HistoryPointDto {
    pub timestamp_ms: i64,
    pub status: String,
    pub value: f64,
    pub error: String,
}
