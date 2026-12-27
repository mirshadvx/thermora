use std::io;

use crate::models::HardwareSnapshot;

pub trait HardwareMonitor {
    fn snapshot(&self) -> io::Result<HardwareSnapshot>;
}
