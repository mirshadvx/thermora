use std::time::Duration;

use thermora_core::{
    BackendStatus, MetricId, MetricKind, MetricReading, SensorValue, TelemetrySource,
};

use thermora_ipc::{BackendDto, MetricDto, TelemetryDto};

use crate::state::StateSnapshot;

fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn kind_name(kind: &MetricKind) -> &'static str {
    match kind {
        MetricKind::Temperature => "temperature",
        MetricKind::FanSpeed => "fan_speed",
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8] = b"0123456789abcdef";

    let mut result = String::with_capacity(bytes.len() * 2);

    for &byte in bytes {
        result.push(char::from(DIGITS[(byte >> 4) as usize]));
        result.push(char::from(DIGITS[(byte & 15) as usize]));
    }

    result
}

pub fn encode_metric_id(id: &MetricId) -> String {
    match id {
        MetricId::Hwmon {
            location,
            driver,
            kind,
            channel,
        } => format!(
            "hwmon:{}:{}:{}:{}",
            hex(location.as_os_str().as_encoded_bytes()),
            hex(driver.as_bytes()),
            kind_name(kind),
            channel,
        ),

        MetricId::Nvidia { uuid, kind } => {
            format!("nvidia:{}:{}", hex(uuid.as_bytes()), kind_name(kind),)
        }
    }
}

fn map_backend(status: &BackendStatus) -> BackendDto {
    match status {
        BackendStatus::Ready => BackendDto {
            status: "ready".into(),
            error: String::new(),
        },

        BackendStatus::Disabled => BackendDto {
            status: "disabled".into(),
            error: String::new(),
        },

        BackendStatus::Failed(error) => BackendDto {
            status: "failed".into(),
            error: error.clone(),
        },
    }
}

fn map_metric(metric: &MetricReading) -> MetricDto {
    let source = match &metric.source {
        TelemetrySource::Hwmon => "hwmon",
        TelemetrySource::Nvidia => "nvidia",
    };

    let (available, value, error) = match (&metric.kind, &metric.value) {
        (MetricKind::Temperature, Ok(SensorValue::TemperatureCelsius(value)))
            if value.is_finite() =>
        {
            (true, *value, String::new())
        }

        (MetricKind::FanSpeed, Ok(SensorValue::FanRpm(rpm))) => {
            (true, f64::from(*rpm), String::new())
        }

        (_, Err(error)) => (false, 0.0, error.clone()),

        _ => (false, 0.0, "Invalid metric value or type".into()),
    };

    MetricDto {
        id: metric.id.as_ref().map(encode_metric_id).unwrap_or_default(),
        source: source.into(),
        device_name: metric.device_name.clone(),
        label: metric.label.clone(),
        kind: kind_name(&metric.kind).into(),
        available,
        value,
        error,
    }
}

pub fn map_snapshot(snapshot: &StateSnapshot) -> TelemetryDto {
    let frame = &snapshot.frame;

    TelemetryDto {
        sequence: snapshot.worker_stats.frames_collected,
        age_ms: duration_ms(snapshot.received_at.elapsed()),
        collection_ms: duration_ms(frame.collection_duration),
        hwmon: map_backend(&frame.hwmon_status),
        nvidia: map_backend(&frame.nvidia_status),
        metrics: frame.metrics.iter().map(map_metric).collect(),
        warnings: frame.warnings.clone(),
    }
}

pub fn map_history_point(
    point: &thermora_core::metric_history::MetricPoint,
) -> thermora_ipc::HistoryPointDto {
    use thermora_core::metric_history::PointValue;

    let timestamp_ms = match point.sampled_at.duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_millis()).unwrap_or(i64::MAX),

        Err(error) => -i64::try_from(error.duration().as_millis()).unwrap_or(i64::MAX),
    };

    let (status, value, error) = match &point.value {
        PointValue::Reading(SensorValue::TemperatureCelsius(value)) if value.is_finite() => {
            ("available", *value, String::new())
        }

        PointValue::Reading(SensorValue::FanRpm(rpm)) => {
            ("available", f64::from(*rpm), String::new())
        }

        PointValue::Unavailable(error) => ("unavailable", 0.0, error.clone()),

        PointValue::Missing => ("missing", 0.0, String::new()),

        _ => ("unavailable", 0.0, "Invalid metric value".into()),
    };

    thermora_ipc::HistoryPointDto {
        timestamp_ms,
        status: status.into(),
        value,
        error,
    }
}
