use nvml_wrapper::{Nvml, enum_wrappers::device::TemperatureSensor, error::NvmlError};

#[derive(Debug)]
pub struct NvidiaGpuReading {
    pub name: Result<String, NvmlError>,
    pub uuid: Result<String, NvmlError>,
    pub temperature_celsius: Result<u32, NvmlError>,
}

#[derive(Debug)]
pub struct NvidiaDeviceSample {
    pub index: u32,
    pub reading: Result<NvidiaGpuReading, NvmlError>,
}

pub struct NvidiaMonitor {
    nvml: Nvml,
}

impl NvidiaMonitor {
    pub fn new() -> Result<Self, NvmlError> {
        Ok(Self {
            nvml: Nvml::init()?,
        })
    }

    pub fn sample(&self) -> Result<Vec<NvidiaDeviceSample>, NvmlError> {
        let count = self.nvml.device_count()?;

        Ok(collect_devices(count, |index| {
            let device = self.nvml.device_by_index(index)?;

            Ok(NvidiaGpuReading {
                name: device.name(),
                uuid: device.uuid(),
                temperature_celsius: device.temperature(TemperatureSensor::Gpu),
            })
        }))
    }
}

fn collect_devices(
    count: u32,
    mut read: impl FnMut(u32) -> Result<NvidiaGpuReading, NvmlError>,
) -> Vec<NvidiaDeviceSample> {
    (0..count)
        .map(|index| NvidiaDeviceSample {
            index,
            reading: read(index),
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;

    fn mock_reading(index: u32) -> NvidiaGpuReading {
        NvidiaGpuReading {
            name: Ok(format!("Mock GPU {index}")),
            uuid: Ok(format!("mock-uuid-{index}")),
            temperature_celsius: Ok(45),
        }
    }

    #[test]
    fn handles_no_devices() {
        let devices = collect_devices(0, |_| {
            panic!("No GPU should be queried");
        });

        assert!(devices.is_empty());
    }

    #[test]
    fn collects_multiple_gpus() {
        let devices = collect_devices(2, |index| Ok(mock_reading(index)));

        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].index, 0);
        assert_eq!(devices[1].index, 1);

        let reading = devices[1].reading.as_ref().unwrap();

        assert_eq!(reading.uuid.as_ref().unwrap(), "mock-uuid-1");

        assert_eq!(*reading.temperature_celsius.as_ref().unwrap(), 45);
    }

    #[test]
    fn preserves_device_failures() {
        let devices = collect_devices(2, |index| {
            if index == 0 {
                Err(NvmlError::NotSupported)
            } else {
                Ok(mock_reading(index))
            }
        });

        assert_eq!(devices.len(), 2);
        assert!(devices[0].reading.is_err());
        assert!(devices[1].reading.is_ok());
    }

    #[test]
    fn preserves_partial_readings() {
        let devices = collect_devices(1, |index| {
            let mut reading = mock_reading(index);

            reading.temperature_celsius = Err(NvmlError::NotSupported);

            Ok(reading)
        });

        let reading = devices[0].reading.as_ref().unwrap();

        assert!(reading.name.is_ok());
        assert!(reading.uuid.is_ok());
        assert!(reading.temperature_celsius.is_err());
    }
}
