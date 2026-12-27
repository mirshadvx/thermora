use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use thermora_core::SensorValue;

use crate::errors::SensorReadError;
use crate::identity::SensorIdentity;
use crate::inventory::{self, SensorDescriptor};
use crate::readings::read_sensor;

#[derive(Debug)]
pub struct SensorReading {
    pub identity: Option<SensorIdentity>,
    pub descriptor: SensorDescriptor,
    pub value: Result<SensorValue, SensorReadError>,
}

#[derive(Debug)]
pub struct DeviceSample {
    pub name: String,
    pub path: PathBuf,
    pub readings: Vec<SensorReading>,
}

#[derive(Debug)]
pub struct SamplingFrame {
    pub sampled_at: SystemTime,
    pub collection_duration: Duration,
    pub devices: Vec<DeviceSample>,
    pub warnings: Vec<String>,
}

pub fn collect_frame(root: &Path) -> io::Result<SamplingFrame> {
    let started_at = Instant::now();
    let sampled_at = SystemTime::now();

    let inventory = inventory::discover(root)?;

    let mut devices = Vec::new();

    for device in inventory.devices {
        if device.sensors.is_empty() {
            continue;
        }

        let mut readings = Vec::new();

        for sensor in device.sensors {
            let identity = device
                .identity
                .as_ref()
                .map(|device_identity| SensorIdentity {
                    device: device_identity.clone(),
                    kind: sensor.kind,
                    channel: sensor.channel,
                });

            let value = read_sensor(&sensor);

            readings.push(SensorReading {
                identity,
                descriptor: sensor,
                value,
            });
        }

        devices.push(DeviceSample {
            name: device.name,
            path: device.path,
            readings,
        });
    }

    Ok(SamplingFrame {
        sampled_at,
        collection_duration: started_at.elapsed(),
        devices,
        warnings: inventory.warnings,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn collects_sensor_frame() -> io::Result<()> {
        let directory = tempdir()?;
        let device = directory.path().join("hwmon0");

        fs::create_dir_all(&device)?;
        fs::write(device.join("name"), "k10temp")?;
        fs::write(device.join("temp1_input"), "63800")?;

        let frame = collect_frame(directory.path())?;

        assert_eq!(frame.devices.len(), 1);
        assert_eq!(frame.devices[0].readings.len(), 1);

        assert!(matches!(
            frame.devices[0].readings[0].value,
            Ok(SensorValue::TemperatureCelsius(63.8))
        ));

        Ok(())
    }

    #[test]
    fn preserves_sensor_errors() -> io::Result<()> {
        let directory = tempdir()?;
        let device = directory.path().join("hwmon1");

        fs::create_dir_all(&device)?;
        fs::write(device.join("name"), "test-device")?;
        fs::write(device.join("temp1_input"), "invalid")?;
        fs::write(device.join("fan1_input"), "2700")?;

        let frame = collect_frame(directory.path())?;

        let readings = &frame.devices[0].readings;

        assert_eq!(readings.len(), 2);

        assert!(readings.iter().any(|reading| { reading.value.is_err() }));

        assert!(
            readings
                .iter()
                .any(|reading| { matches!(reading.value, Ok(SensorValue::FanRpm(2700))) })
        );

        Ok(())
    }

    #[test]
    fn refreshes_sensor_values() -> io::Result<()> {
        let directory = tempdir()?;
        let device = directory.path().join("hwmon0");

        fs::create_dir_all(&device)?;
        fs::write(device.join("name"), "k10temp")?;

        let input = device.join("temp1_input");

        fs::write(&input, "50000")?;

        let first_frame = collect_frame(directory.path())?;

        fs::write(&input, "65000")?;

        let second_frame = collect_frame(directory.path())?;

        assert!(matches!(
            first_frame.devices[0].readings[0].value,
            Ok(SensorValue::TemperatureCelsius(50.0))
        ));

        assert!(matches!(
            second_frame.devices[0].readings[0].value,
            Ok(SensorValue::TemperatureCelsius(65.0))
        ));

        Ok(())
    }
}
