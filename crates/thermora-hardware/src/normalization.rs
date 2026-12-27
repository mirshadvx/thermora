use std::collections::HashMap;

use thermora_core::{
    BackendStatus, MetricId, MetricKind, MetricReading, SensorValue, TelemetryFrame,
    TelemetrySource,
};

use crate::inventory::SensorKind;
use crate::nvidia::NvidiaDeviceSample;
use crate::sampling::SamplingFrame;
use crate::unified::{BackendSample, UnifiedFrame};

pub fn normalize(frame: &UnifiedFrame) -> TelemetryFrame {
    let mut telemetry = TelemetryFrame {
        sampled_at: frame.sampled_at,
        collection_duration: frame.collection_duration,
        hwmon_status: backend_status(&frame.hwmon),
        nvidia_status: backend_status(&frame.nvidia),
        metrics: Vec::new(),
        warnings: Vec::new(),
    };

    if let BackendSample::Ready(sample) = &frame.hwmon {
        normalize_hwmon(sample, &mut telemetry);
    }

    if let BackendSample::Ready(devices) = &frame.nvidia {
        normalize_nvidia(devices, &mut telemetry);
    }

    reject_duplicate_ids(&mut telemetry);

    telemetry
}

fn backend_status<T>(sample: &BackendSample<T>) -> BackendStatus {
    match sample {
        BackendSample::Disabled => BackendStatus::Disabled,

        BackendSample::Ready(_) => BackendStatus::Ready,

        BackendSample::Failed(reason) => BackendStatus::Failed(reason.clone()),
    }
}

fn normalize_hwmon(frame: &SamplingFrame, telemetry: &mut TelemetryFrame) {
    telemetry.warnings.extend(
        frame
            .warnings
            .iter()
            .map(|warning| format!("Hwmon: {warning}")),
    );

    for device in &frame.devices {
        for reading in &device.readings {
            let kind = match reading.descriptor.kind {
                SensorKind::Temperature => MetricKind::Temperature,

                SensorKind::FanSpeed => MetricKind::FanSpeed,
            };

            let id = reading.identity.as_ref().map(|identity| MetricId::Hwmon {
                location: identity.device.location.clone(),
                driver: identity.device.hwmon_name.clone(),
                kind,
                channel: identity.channel,
            });

            let label = reading
                .descriptor
                .label
                .clone()
                .unwrap_or_else(|| match kind {
                    MetricKind::Temperature => {
                        format!("Temperature {}", reading.descriptor.channel)
                    }

                    MetricKind::FanSpeed => {
                        format!("Fan {}", reading.descriptor.channel)
                    }
                });

            let value = reading
                .value
                .as_ref()
                .copied()
                .map_err(|err| err.to_string());

            telemetry.metrics.push(MetricReading {
                id,
                source: TelemetrySource::Hwmon,
                device_name: device.name.clone(),
                label,
                kind,
                value,
            });
        }
    }
}

fn normalize_nvidia(devices: &[NvidiaDeviceSample], telemetry: &mut TelemetryFrame) {
    for device in devices {
        let fallback_name = format!("NVIDIA GPU {}", device.index);

        let (id, device_name, value) = match &device.reading {
            Ok(reading) => {
                let name = match &reading.name {
                    Ok(name) => name.clone(),

                    Err(err) => {
                        telemetry
                            .warnings
                            .push(format!("GPU {} name unavailable: {err}", device.index));

                        fallback_name
                    }
                };

                let id = match &reading.uuid {
                    Ok(uuid) if !uuid.trim().is_empty() => Some(MetricId::Nvidia {
                        uuid: uuid.clone(),
                        kind: MetricKind::Temperature,
                    }),

                    Ok(_) => {
                        telemetry
                            .warnings
                            .push(format!("GPU {} returned an empty UUID", device.index));

                        None
                    }

                    Err(err) => {
                        telemetry
                            .warnings
                            .push(format!("GPU {} UUID unavailable: {err}", device.index));

                        None
                    }
                };

                let value = reading
                    .temperature_celsius
                    .as_ref()
                    .map(|temperature| SensorValue::TemperatureCelsius(f64::from(*temperature)))
                    .map_err(|err| err.to_string());

                (id, name, value)
            }

            Err(err) => (None, fallback_name, Err(err.to_string())),
        };

        telemetry.metrics.push(MetricReading {
            id,
            source: TelemetrySource::Nvidia,
            device_name,
            label: "GPU temperature".to_string(),
            kind: MetricKind::Temperature,
            value,
        });
    }
}

fn reject_duplicate_ids(telemetry: &mut TelemetryFrame) {
    let mut counts = HashMap::new();

    for metric in &telemetry.metrics {
        if let Some(id) = &metric.id {
            *counts.entry(id.clone()).or_insert(0usize) += 1;
        }
    }

    for metric in &mut telemetry.metrics {
        let duplicate = metric
            .id
            .as_ref()
            .is_some_and(|id| counts.get(id).copied().unwrap_or(0) > 1);

        if duplicate {
            telemetry.warnings.push(format!(
                "Ambiguous metric identity: {} / {}",
                metric.device_name, metric.label
            ));

            metric.id = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;
    use std::time::{Duration, SystemTime};

    use nvml_wrapper::error::NvmlError;
    use tempfile::tempdir;

    use crate::nvidia::NvidiaGpuReading;
    use crate::unified::{NvidiaPolicy, UnifiedMonitor};

    fn mock_gpu(index: u32) -> NvidiaDeviceSample {
        NvidiaDeviceSample {
            index,
            reading: Ok(NvidiaGpuReading {
                name: Ok("Mock NVIDIA GPU".to_string()),
                uuid: Ok(format!("mock-gpu-{index}")),
                temperature_celsius: Ok(46),
            }),
        }
    }

    fn nvidia_frame(devices: Vec<NvidiaDeviceSample>) -> UnifiedFrame {
        UnifiedFrame {
            sampled_at: SystemTime::now(),
            collection_duration: Duration::ZERO,
            hwmon: BackendSample::Disabled,
            nvidia: BackendSample::Ready(devices),
        }
    }

    #[test]
    fn normalizes_nvidia_temperature() {
        let frame = nvidia_frame(vec![mock_gpu(0)]);

        let normalized = normalize(&frame);

        assert_eq!(normalized.metrics.len(), 1);

        let metric = &normalized.metrics[0];

        assert_eq!(metric.source, TelemetrySource::Nvidia);
        assert_eq!(metric.kind, MetricKind::Temperature);

        assert_eq!(
            metric.value.as_ref().unwrap(),
            &SensorValue::TemperatureCelsius(46.0)
        );

        assert!(metric.id.is_some());
    }

    #[test]
    fn preserves_disabled_backend() {
        let frame = nvidia_frame(Vec::new());

        let normalized = normalize(&frame);

        assert_eq!(normalized.hwmon_status, BackendStatus::Disabled);
    }

    #[test]
    fn preserves_backend_failure() {
        let frame = UnifiedFrame {
            sampled_at: SystemTime::now(),
            collection_duration: Duration::ZERO,
            hwmon: BackendSample::Failed("Mock failure".to_string()),
            nvidia: BackendSample::Disabled,
        };

        let normalized = normalize(&frame);

        assert_eq!(
            normalized.hwmon_status,
            BackendStatus::Failed("Mock failure".to_string())
        );
    }

    #[test]
    fn preserves_failed_gpu_reading() {
        let frame = nvidia_frame(vec![NvidiaDeviceSample {
            index: 0,
            reading: Err(NvmlError::NotSupported),
        }]);

        let normalized = normalize(&frame);

        assert_eq!(normalized.metrics.len(), 1);
        assert!(normalized.metrics[0].value.is_err());
        assert!(normalized.metrics[0].id.is_none());
    }

    #[test]
    fn rejects_duplicate_metric_ids() {
        let frame = nvidia_frame(vec![mock_gpu(0), mock_gpu(0)]);

        let normalized = normalize(&frame);

        assert_eq!(normalized.metrics.len(), 2);

        assert!(normalized.metrics.iter().all(|metric| metric.id.is_none()));

        assert!(!normalized.warnings.is_empty());
    }

    #[test]
    fn preserves_zero_rpm() {
        let root = tempdir().unwrap();
        let device = root.path().join("hwmon0");

        fs::create_dir(&device).unwrap();

        fs::write(device.join("name"), "hp\n").unwrap();
        fs::write(device.join("fan2_input"), "0\n").unwrap();

        let monitor = UnifiedMonitor::new(root.path().to_path_buf(), NvidiaPolicy::Disabled);

        let normalized = normalize(&monitor.sample());

        assert_eq!(normalized.metrics.len(), 1);

        let metric = &normalized.metrics[0];

        assert_eq!(metric.kind, MetricKind::FanSpeed);

        assert_eq!(metric.value.as_ref().unwrap(), &SensorValue::FanRpm(0));
    }
}
