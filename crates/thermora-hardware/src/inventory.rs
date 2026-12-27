use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::identity::{DeviceIdentity, identify_device};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SensorKind {
    Temperature,
    FanSpeed,
}

#[derive(Debug)]
pub struct SensorDescriptor {
    pub kind: SensorKind,
    pub channel: u32,
    pub label: Option<String>,
    pub input_path: PathBuf,
}

#[derive(Debug)]
pub struct HwmonDevice {
    pub name: String,
    pub path: PathBuf,
    pub identity: Option<DeviceIdentity>,
    pub sensors: Vec<SensorDescriptor>,
}

#[derive(Debug, Default)]
pub struct HardwareInventory {
    pub devices: Vec<HwmonDevice>,
    pub warnings: Vec<String>,
}

fn parse_sensor_filename(filename: &str) -> Option<(SensorKind, u32)> {
    let attribute = filename.strip_suffix("_input")?;

    let (kind, channel) = if let Some(channel) = attribute.strip_prefix("temp") {
        (SensorKind::Temperature, channel)
    } else {
        let channel = attribute.strip_prefix("fan")?;
        (SensorKind::FanSpeed, channel)
    };

    if channel.is_empty() || !channel.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }

    let channel = channel.parse::<u32>().ok()?;

    if channel == 0 {
        return None;
    }

    Some((kind, channel))
}

fn discover_sensors(path: &Path) -> io::Result<Vec<SensorDescriptor>> {
    let mut sensors = Vec::new();

    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let filename = entry.file_name();

        let Some(filename) = filename.to_str() else {
            continue;
        };

        let Some((kind, channel)) = parse_sensor_filename(filename) else {
            continue;
        };

        let prefix = match kind {
            SensorKind::Temperature => "temp",
            SensorKind::FanSpeed => "fan",
        };

        let label_path = path.join(format!("{prefix}{channel}_label"));

        let label = fs::read_to_string(label_path)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());

        sensors.push(SensorDescriptor {
            kind,
            channel,
            label,
            input_path: entry.path(),
        });
    }

    sensors.sort_by_key(|sensor| (sensor.kind, sensor.channel));

    Ok(sensors)
}

pub fn discover(root: &Path) -> io::Result<HardwareInventory> {
    let mut inventory = HardwareInventory::default();

    for entry in fs::read_dir(root)? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                inventory.warnings.push(err.to_string());
                continue;
            }
        };

        let path = entry.path();
        let filename = entry.file_name();

        let Some(filename) = filename.to_str() else {
            continue;
        };

        let Some(index) = filename.strip_prefix("hwmon") else {
            continue;
        };

        if index.is_empty() || !index.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }

        let name = match fs::read_to_string(path.join("name")) {
            Ok(name) => name.trim().to_owned(),
            Err(err) => {
                inventory
                    .warnings
                    .push(format!("{}: {}", path.display(), err));

                continue;
            }
        };

        let sensors = match discover_sensors(&path) {
            Ok(sensors) => sensors,
            Err(err) => {
                inventory
                    .warnings
                    .push(format!("{}: {}", path.display(), err));

                continue;
            }
        };

        let identity = match identify_device(&path, &name) {
            Ok(identity) => Some(identity),

            Err(err) => {
                inventory.warnings.push(format!(
                    "Identity unavailable for {}: {err}",
                    path.display()
                ));

                None
            }
        };

        inventory.devices.push(HwmonDevice {
            name,
            path,
            identity,
            sensors,
        });
    }

    let mut identity_counts = HashMap::new();

    for device in &inventory.devices {
        if let Some(identity) = &device.identity {
            *identity_counts.entry(identity.clone()).or_insert(0usize) += 1;
        }
    }

    for device in &mut inventory.devices {
        let ambiguous = device
            .identity
            .as_ref()
            .is_some_and(|identity| identity_counts.get(identity).copied().unwrap_or(0) > 1);

        if ambiguous {
            inventory.warnings.push(format!(
                "Ambiguous hardware identity: {}",
                device.path.display()
            ));

            device.identity = None;
        }
    }

    inventory.devices.sort_by(|a, b| a.path.cmp(&b.path));

    Ok(inventory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn parses_temperature_channel() {
        assert_eq!(
            parse_sensor_filename("temp12_input"),
            Some((SensorKind::Temperature, 12))
        );
    }

    #[test]
    fn parses_fan_channel() {
        assert_eq!(
            parse_sensor_filename("fan2_input"),
            Some((SensorKind::FanSpeed, 2))
        );
    }

    #[test]
    fn rejects_invalid_attributes() {
        for filename in [
            "fan1_max",
            "temp_input",
            "temp0_input",
            "fanx_input",
            "invalid",
        ] {
            assert_eq!(parse_sensor_filename(filename), None);
        }
    }

    #[test]
    fn discovers_multiple_sensors() -> io::Result<()> {
        let directory = tempdir()?;
        let device = directory.path().join("hwmon12");

        fs::create_dir_all(&device)?;

        fs::write(device.join("name"), "test-device\n")?;
        fs::write(device.join("temp1_input"), "53000")?;
        fs::write(device.join("temp1_label"), "CPU")?;
        fs::write(device.join("fan1_input"), "2700")?;
        fs::write(device.join("fan2_input"), "0")?;

        let inventory = discover(directory.path())?;

        assert_eq!(inventory.devices.len(), 1);
        assert_eq!(inventory.devices[0].sensors.len(), 3);

        assert_eq!(
            inventory.devices[0].sensors[0].label.as_deref(),
            Some("CPU")
        );

        assert!(inventory.warnings.is_empty());

        Ok(())
    }
}
