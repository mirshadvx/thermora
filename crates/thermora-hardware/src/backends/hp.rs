use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use thermora_core::CoolingMode;

use crate::identity::{DeviceIdentity, identify_device};
use crate::inventory::{SensorKind, discover};

#[derive(Debug)]
pub struct HpFanProbe {
    pub channel: u32,
    pub current_rpm: io::Result<u32>,
    pub reported_max_rpm: io::Result<u32>,
    pub target_rpm: io::Result<u32>,
}

pub struct HpControlProbe {
    pub path: PathBuf,
    pub identity: DeviceIdentity,
    pub reported_mode: io::Result<CoolingMode>,
    pub fans: Vec<HpFanProbe>,
    pub warnings: Vec<String>,
}

fn read_number(path: &Path) -> io::Result<u32> {
    let raw = fs::read_to_string(path)?;

    raw.trim()
        .parse::<u32>()
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

fn read_mode(path: &Path) -> io::Result<CoolingMode> {
    let value = read_number(&path.join("pwm1_enable"))?;

    Ok(match value {
        0 => CoolingMode::Maximum,
        1 => CoolingMode::Manual,
        2 => CoolingMode::Automatic,
        other => CoolingMode::Unknown(other),
    })
}

fn probe_fan(path: &Path, channel: u32) -> HpFanProbe {
    HpFanProbe {
        channel,

        current_rpm: read_number(&path.join(format!("fan{channel}_input"))),

        reported_max_rpm: read_number(&path.join(format!("fan{channel}_max"))),

        target_rpm: read_number(&path.join(format!("fan{channel}_target"))),
    }
}

pub fn probe_hp(root: &Path) -> io::Result<HpControlProbe> {
    let inventory = discover(root)?;

    let mut hp_devices = inventory
        .devices
        .into_iter()
        .filter(|device| device.name == "hp");

    let device = hp_devices
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No HP hwmon device found"))?;

    if hp_devices.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Multiple HP hwmon devices found",
        ));
    }

    let identity = match device.identity {
        Some(identity) => identity,
        None => identify_device(&device.path, &device.name)?,
    };

    let fans = device
        .sensors
        .iter()
        .filter(|sensor| sensor.kind == SensorKind::FanSpeed)
        .map(|sensor| probe_fan(&device.path, sensor.channel))
        .collect();

    Ok(HpControlProbe {
        path: device.path.clone(),
        identity,
        reported_mode: read_mode(&device.path),
        fans,
        warnings: inventory.warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use tempfile::{TempDir, tempdir};

    fn fixture() -> TempDir {
        let root = tempdir().unwrap();

        let device = root.path().join("hwmon0");

        fs::create_dir(&device).unwrap();

        for (name, value) in [
            ("name", "hp\n"),
            ("pwm1_enable", "2\n"),
            ("fan1_input", "2700\n"),
            ("fan2_input", "0\n"),
            ("fan1_max", "4300\n"),
            ("fan2_max", "4100\n"),
            ("fan1_target", "2800\n"),
            ("fan2_target", "2500\n"),
        ] {
            fs::write(device.join(name), value).unwrap();
        }

        root
    }

    #[test]
    fn reads_hp_fan_information() {
        let root = fixture();

        let probe = probe_hp(root.path()).unwrap();

        assert_eq!(probe.fans.len(), 2);

        assert_eq!(*probe.fans[0].current_rpm.as_ref().unwrap(), 2700);

        assert_eq!(*probe.fans[1].current_rpm.as_ref().unwrap(), 0);
    }

    #[test]
    fn reads_reported_maximum() {
        let root = fixture();

        let probe = probe_hp(root.path()).unwrap();

        assert_eq!(*probe.fans[0].reported_max_rpm.as_ref().unwrap(), 4300);
    }

    #[test]
    fn preserves_missing_target_readback() {
        let root = fixture();

        fs::remove_file(root.path().join("hwmon0/fan2_target")).unwrap();

        let probe = probe_hp(root.path()).unwrap();

        assert!(probe.fans[1].target_rpm.is_err());

        assert!(probe.fans[1].current_rpm.is_ok());
    }

    #[test]
    fn preserves_unknown_cooling_mode() {
        let root = fixture();

        fs::write(root.path().join("hwmon0/pwm1_enable"), "9\n").unwrap();

        let probe = probe_hp(root.path()).unwrap();

        assert!(matches!(probe.reported_mode, Ok(CoolingMode::Unknown(9))));
    }

    #[test]
    fn rejects_missing_hp_device() {
        let root = tempdir().unwrap();

        assert!(probe_hp(root.path()).is_err());
    }

    #[test]
    fn rejects_multiple_hp_devices() {
        let root = fixture();

        let second = root.path().join("hwmon1");

        fs::create_dir(&second).unwrap();

        fs::write(second.join("name"), "hp\n").unwrap();

        assert!(probe_hp(root.path()).is_err());
    }
}
