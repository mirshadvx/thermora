use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use thermora_core::{CoolingMode, Fan, HardwareMonitor, HardwareSnapshot};

pub struct HwmonMonitor {
    root: PathBuf,
}

impl HwmonMonitor {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn read_number(path: &Path) -> io::Result<u32> {
        fs::read_to_string(path)?
            .trim()
            .parse::<u32>()
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
    }

    fn read_temperature(path: &Path) -> io::Result<f64> {
        let raw = fs::read_to_string(path)?
            .trim()
            .parse::<i32>()
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

        Ok(f64::from(raw) / 1000.0)
    }

    fn read_fan(path: &Path, id: u8) -> io::Result<Fan> {
        let rpm = Self::read_number(&path.join(format!("fan{}_input", id)))?;

        let max_rpm = Self::read_number(&path.join(format!("fan{}_max", id))).ok();

        Ok(Fan { id, rpm, max_rpm })
    }

    fn read_mode(path: &Path) -> io::Result<CoolingMode> {
        let value = Self::read_number(&path.join("pwm1_enable"))?;

        Ok(match value {
            0 => CoolingMode::Maximum,
            1 => CoolingMode::Manual,
            2 => CoolingMode::Automatic,
            other => CoolingMode::Unknown(other),
        })
    }
}

impl HardwareMonitor for HwmonMonitor {
    fn snapshot(&self) -> io::Result<HardwareSnapshot> {
        let mut snapshot = HardwareSnapshot::default();

        for device in fs::read_dir(&self.root)? {
            let path = device?.path();

            let name = match fs::read_to_string(path.join("name")) {
                Ok(name) => name,
                Err(err) => {
                    snapshot
                        .warnings
                        .push(format!("{}: {}", path.display(), err));
                    continue;
                }
            };

            match name.trim() {
                "k10temp" => match Self::read_temperature(&path.join("temp1_input")) {
                    Ok(temp) => {
                        snapshot.cpu_temperature = Some(temp);
                    }
                    Err(err) => {
                        snapshot.warnings.push(format!("CPU sensor: {}", err));
                    }
                },

                "amdgpu" => match Self::read_temperature(&path.join("temp1_input")) {
                    Ok(temp) => {
                        snapshot.gpu_temperature = Some(temp);
                    }
                    Err(err) => {
                        snapshot.warnings.push(format!("GPU sensor: {}", err));
                    }
                },

                "hp" => {
                    match Self::read_mode(&path) {
                        Ok(mode) => {
                            snapshot.cooling_mode = Some(mode);
                        }
                        Err(err) => {
                            snapshot.warnings.push(format!("Cooling mode: {}", err));
                        }
                    }

                    for id in 1..=2 {
                        match Self::read_fan(&path, id) {
                            Ok(fan) => snapshot.fans.push(fan),
                            Err(err) => {
                                snapshot.warnings.push(format!("Fan {}: {}", id, err));
                            }
                        }
                    }
                }

                _ => {}
            }
        }

        Ok(snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn create_device(
        root: &Path,
        directory: &str,
        name: &str,
        attributes: &[(&str, &str)],
    ) -> io::Result<()> {
        let path = root.join(directory);

        fs::create_dir_all(&path)?;
        fs::write(path.join("name"), name)?;

        for (attribute, value) in attributes {
            fs::write(path.join(attribute), value)?;
        }

        Ok(())
    }

    #[test]
    fn reads_cpu_temperature() -> io::Result<()> {
        let directory = tempdir()?;

        create_device(
            directory.path(),
            "hwmon5",
            "k10temp",
            &[("temp1_input", "53500\n")],
        )?;

        let monitor = HwmonMonitor::new(directory.path().to_path_buf());

        let snapshot = monitor.snapshot()?;

        assert_eq!(snapshot.cpu_temperature, Some(53.5));

        Ok(())
    }

    #[test]
    fn reads_both_fans() -> io::Result<()> {
        let directory = tempdir()?;

        create_device(
            directory.path(),
            "hwmon9",
            "hp",
            &[
                ("fan1_input", "2691"),
                ("fan1_max", "4300"),
                ("fan2_input", "0"),
                ("fan2_max", "4100"),
                ("pwm1_enable", "2"),
            ],
        )?;

        let monitor = HwmonMonitor::new(directory.path().to_path_buf());

        let snapshot = monitor.snapshot()?;

        assert_eq!(snapshot.fans.len(), 2);

        assert_eq!(snapshot.fans[0].rpm, 2691);
        assert_eq!(snapshot.fans[0].max_rpm, Some(4300));

        assert_eq!(snapshot.fans[1].rpm, 0);
        assert_eq!(snapshot.fans[1].max_rpm, Some(4100));

        assert!(matches!(
            snapshot.cooling_mode,
            Some(CoolingMode::Automatic)
        ));

        Ok(())
    }

    #[test]
    fn handles_invalid_temperature() -> io::Result<()> {
        let directory = tempdir()?;

        create_device(
            directory.path(),
            "hwmon0",
            "k10temp",
            &[("temp1_input", "invalid_data")],
        )?;

        let monitor = HwmonMonitor::new(directory.path().to_path_buf());

        let snapshot = monitor.snapshot()?;

        assert_eq!(snapshot.cpu_temperature, None);
        assert!(!snapshot.warnings.is_empty());

        Ok(())
    }

    #[test]
    fn handles_missing_hardware() -> io::Result<()> {
        let directory = tempdir()?;

        let monitor = HwmonMonitor::new(directory.path().to_path_buf());

        let snapshot = monitor.snapshot()?;

        assert!(snapshot.cpu_temperature.is_none());
        assert!(snapshot.gpu_temperature.is_none());
        assert!(snapshot.fans.is_empty());
        assert!(snapshot.cooling_mode.is_none());

        Ok(())
    }

    #[test]
    fn handles_unknown_cooling_mode() -> io::Result<()> {
        let directory = tempdir()?;

        create_device(
            directory.path(),
            "hwmon3",
            "hp",
            &[
                ("fan1_input", "2700"),
                ("fan2_input", "2500"),
                ("pwm1_enable", "99"),
            ],
        )?;

        let monitor = HwmonMonitor::new(directory.path().to_path_buf());

        let snapshot = monitor.snapshot()?;

        assert!(matches!(
            snapshot.cooling_mode,
            Some(CoolingMode::Unknown(99))
        ));

        Ok(())
    }
}
