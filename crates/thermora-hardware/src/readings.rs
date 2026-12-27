use std::fs;

use thermora_core::SensorValue;

use crate::errors::SensorReadError;
use crate::inventory::{SensorDescriptor, SensorKind};

pub fn read_sensor(sensor: &SensorDescriptor) -> Result<SensorValue, SensorReadError> {
    let raw =
        fs::read_to_string(&sensor.input_path).map_err(|source| SensorReadError::ReadFailed {
            path: sensor.input_path.clone(),
            source,
        })?;

    let value = raw.trim();

    match sensor.kind {
        SensorKind::Temperature => {
            let millidegrees =
                value
                    .parse::<i32>()
                    .map_err(|source| SensorReadError::InvalidValue {
                        path: sensor.input_path.clone(),
                        value: value.to_owned(),
                        source,
                    })?;

            Ok(SensorValue::TemperatureCelsius(
                f64::from(millidegrees) / 1000.0,
            ))
        }

        SensorKind::FanSpeed => {
            let rpm = value
                .parse::<u32>()
                .map_err(|source| SensorReadError::InvalidValue {
                    path: sensor.input_path.clone(),
                    value: value.to_owned(),
                    source,
                })?;

            Ok(SensorValue::FanRpm(rpm))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use tempfile::tempdir;

    fn test_sensor(kind: SensorKind, directory: &std::path::Path) -> SensorDescriptor {
        SensorDescriptor {
            kind,
            channel: 1,
            label: None,
            input_path: directory.join("sensor_input"),
        }
    }

    #[test]
    fn reads_temperature() -> io::Result<()> {
        let directory = tempdir()?;

        let sensor = test_sensor(SensorKind::Temperature, directory.path());

        fs::write(&sensor.input_path, "60800\n")?;

        assert!(matches!(
            read_sensor(&sensor),
            Ok(SensorValue::TemperatureCelsius(60.8))
        ));

        Ok(())
    }

    #[test]
    fn reads_fan_speed() -> io::Result<()> {
        let directory = tempdir()?;

        let sensor = test_sensor(SensorKind::FanSpeed, directory.path());

        fs::write(&sensor.input_path, "2702")?;

        assert!(matches!(
            read_sensor(&sensor),
            Ok(SensorValue::FanRpm(2702))
        ));

        Ok(())
    }

    #[test]
    fn accepts_zero_rpm() -> io::Result<()> {
        let directory = tempdir()?;

        let sensor = test_sensor(SensorKind::FanSpeed, directory.path());

        fs::write(&sensor.input_path, "0")?;

        assert!(matches!(read_sensor(&sensor), Ok(SensorValue::FanRpm(0))));

        Ok(())
    }

    #[test]
    fn rejects_invalid_value() -> io::Result<()> {
        let directory = tempdir()?;

        let sensor = test_sensor(SensorKind::Temperature, directory.path());

        fs::write(&sensor.input_path, "invalid")?;

        assert!(matches!(
            read_sensor(&sensor),
            Err(SensorReadError::InvalidValue { .. })
        ));

        Ok(())
    }

    #[test]
    fn handles_missing_file() -> io::Result<()> {
        let directory = tempdir()?;

        let sensor = test_sensor(SensorKind::FanSpeed, directory.path());

        assert!(matches!(
            read_sensor(&sensor),
            Err(SensorReadError::ReadFailed { .. })
        ));

        Ok(())
    }
}
