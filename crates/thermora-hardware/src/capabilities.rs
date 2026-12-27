use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::inventory;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlKind {
    RpmTarget,
    PwmDuty,
    CoolingMode,
}

#[derive(Debug)]
pub struct ControlInterface {
    pub kind: ControlKind,
    pub channel: u32,
    pub path: PathBuf,
    pub owner_writable: bool,
}

#[derive(Debug)]
pub struct DeviceCapabilities {
    pub device_name: String,
    pub device_path: PathBuf,
    pub interfaces: Vec<ControlInterface>,
}

#[derive(Debug, Default)]
pub struct CapabilityReport {
    pub devices: Vec<DeviceCapabilities>,
    pub warnings: Vec<String>,
}

fn parse_channel(value: &str) -> Option<u32> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }

    let channel = value.parse::<u32>().ok()?;

    (channel > 0).then_some(channel)
}

fn parse_control_filename(filename: &str) -> Option<(ControlKind, u32)> {
    if let Some(attribute) = filename.strip_prefix("fan") {
        let channel = attribute.strip_suffix("_target")?;

        return Some((ControlKind::RpmTarget, parse_channel(channel)?));
    }

    let attribute = filename.strip_prefix("pwm")?;

    if let Some(channel) = attribute.strip_suffix("_enable") {
        return Some((ControlKind::CoolingMode, parse_channel(channel)?));
    }

    Some((ControlKind::PwmDuty, parse_channel(attribute)?))
}

pub fn discover_controls(root: &Path) -> io::Result<CapabilityReport> {
    let inventory = inventory::discover(root)?;

    let mut report = CapabilityReport {
        devices: Vec::new(),
        warnings: inventory.warnings,
    };

    for device in inventory.devices {
        let mut capabilities = DeviceCapabilities {
            device_name: device.name,
            device_path: device.path.clone(),
            interfaces: Vec::new(),
        };

        let entries = match fs::read_dir(&device.path) {
            Ok(entries) => entries,

            Err(err) => {
                report
                    .warnings
                    .push(format!("{}: {err}", device.path.display()));

                continue;
            }
        };

        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,

                Err(err) => {
                    report.warnings.push(err.to_string());
                    continue;
                }
            };

            let filename = entry.file_name();

            let Some(filename) = filename.to_str() else {
                continue;
            };

            let Some((kind, channel)) = parse_control_filename(filename) else {
                continue;
            };

            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,

                Err(err) => {
                    report
                        .warnings
                        .push(format!("{}: {err}", entry.path().display()));

                    continue;
                }
            };

            if !metadata.is_file() {
                continue;
            }

            let owner_writable = metadata.permissions().mode() & 0o200 != 0;

            capabilities.interfaces.push(ControlInterface {
                kind,
                channel,
                path: entry.path(),
                owner_writable,
            });
        }

        capabilities.interfaces.sort_by(|a, b| a.path.cmp(&b.path));

        report.devices.push(capabilities);
    }

    Ok(report)
}
#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn parses_rpm_target() {
        assert_eq!(
            parse_control_filename("fan2_target"),
            Some((ControlKind::RpmTarget, 2))
        );
    }

    #[test]
    fn parses_pwm_control() {
        assert_eq!(
            parse_control_filename("pwm1"),
            Some((ControlKind::PwmDuty, 1))
        );
    }

    #[test]
    fn parses_cooling_mode() {
        assert_eq!(
            parse_control_filename("pwm1_enable"),
            Some((ControlKind::CoolingMode, 1))
        );
    }

    #[test]
    fn rejects_non_control_attributes() {
        for filename in [
            "fan1_input",
            "fan1_max",
            "temp1_input",
            "pwm1_mode",
            "pwm0",
            "invalid",
        ] {
            assert_eq!(parse_control_filename(filename), None);
        }
    }

    #[test]
    fn discovers_exposed_control_interfaces() -> io::Result<()> {
        let directory = tempdir()?;
        let device = directory.path().join("hwmon8");

        fs::create_dir_all(&device)?;

        fs::write(device.join("name"), "hp")?;
        fs::write(device.join("fan1_input"), "2700")?;
        fs::write(device.join("fan2_input"), "0")?;
        fs::write(device.join("fan1_target"), "")?;
        fs::write(device.join("fan2_target"), "")?;
        fs::write(device.join("pwm1_enable"), "2")?;

        let report = discover_controls(directory.path())?;

        assert_eq!(report.devices.len(), 1);
        assert_eq!(report.devices[0].interfaces.len(), 3);
        assert!(report.warnings.is_empty());

        Ok(())
    }

    #[test]
    fn detects_read_only_control_attribute() -> io::Result<()> {
        let directory = tempdir()?;
        let device = directory.path().join("hwmon0");

        fs::create_dir_all(&device)?;
        fs::write(device.join("name"), "test-device")?;

        let attribute = device.join("pwm1");

        fs::write(&attribute, "128")?;

        fs::set_permissions(&attribute, fs::Permissions::from_mode(0o444))?;

        let report = discover_controls(directory.path())?;

        let interface = &report.devices[0].interfaces[0];

        assert!(!interface.owner_writable);

        Ok(())
    }
}
