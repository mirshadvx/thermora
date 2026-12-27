#[derive(Debug)]
pub struct Fan {
    pub id: u8,
    pub rpm: u32,
    pub max_rpm: Option<u32>,
}

#[derive(Debug)]
pub enum CoolingMode {
    Maximum,
    Manual,
    Automatic,
    Unknown(u32),
}

#[derive(Debug, Default)]
pub struct HardwareSnapshot {
    pub cpu_temperature: Option<f64>,
    pub gpu_temperature: Option<f64>,
    pub cooling_mode: Option<CoolingMode>,
    pub fans: Vec<Fan>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SensorValue {
    TemperatureCelsius(f64),
    FanRpm(u32),
}
