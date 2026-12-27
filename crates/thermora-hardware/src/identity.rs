use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::inventory::SensorKind;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeviceIdentity {
    pub location: PathBuf,
    pub hwmon_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SensorIdentity {
    pub device: DeviceIdentity,
    pub kind: SensorKind,
    pub channel: u32,
}

pub fn identify_device(hwmon_path: &Path, name: &str) -> io::Result<DeviceIdentity> {
    let canonical = fs::canonicalize(hwmon_path)?;

    let parent = canonical.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Hardware device has no parent path",
        )
    })?;

    let location = if parent.file_name().is_some_and(|name| name == "hwmon") {
        parent.parent().unwrap_or(parent)
    } else {
        parent
    };

    Ok(DeviceIdentity {
        location: location.to_path_buf(),
        hwmon_name: name.to_owned(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn survives_hwmon_renumbering() -> io::Result<()> {
        let directory = tempdir()?;

        let parent = directory.path().join("test-device/hwmon");

        let first_path = parent.join("hwmon6");

        fs::create_dir_all(&first_path)?;

        let first = identify_device(&first_path, "k10temp")?;

        let second_path = parent.join("hwmon9");

        fs::rename(&first_path, &second_path)?;

        let second = identify_device(&second_path, "k10temp")?;

        assert_eq!(first, second);

        Ok(())
    }

    #[test]
    fn distinguishes_different_devices() -> io::Result<()> {
        let directory = tempdir()?;

        let first_path = directory.path().join("device-a/hwmon/hwmon0");

        let second_path = directory.path().join("device-b/hwmon/hwmon1");

        fs::create_dir_all(&first_path)?;
        fs::create_dir_all(&second_path)?;

        let first = identify_device(&first_path, "amdgpu")?;

        let second = identify_device(&second_path, "amdgpu")?;

        assert_ne!(first, second);

        Ok(())
    }

    #[test]
    fn rejects_ambiguous_identities() -> io::Result<()> {
        let directory = tempdir()?;

        for index in 0..2 {
            let path = directory.path().join(format!("hwmon{index}"));

            fs::create_dir_all(&path)?;
            fs::write(path.join("name"), "test-device")?;
            fs::write(path.join("temp1_input"), "50000")?;
        }

        let inventory = crate::inventory::discover(directory.path())?;

        assert_eq!(inventory.devices.len(), 2);

        assert!(
            inventory
                .devices
                .iter()
                .all(|device| { device.identity.is_none() })
        );

        assert!(!inventory.warnings.is_empty());

        Ok(())
    }
}
