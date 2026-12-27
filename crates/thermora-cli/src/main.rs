use std::io;
use std::path::PathBuf;

use thermora_core::{CoolingMode, HardwareMonitor};
use thermora_hardware::HwmonMonitor;

fn main() -> io::Result<()> {
    let monitor = HwmonMonitor::new(PathBuf::from("/sys/class/hwmon"));

    let snapshot = monitor.snapshot()?;

    println!("========== THERMORA ==========");

    match snapshot.cpu_temperature {
        Some(temp) => println!("CPU: {:.1}°C", temp),
        None => println!("CPU temperature unavailable"),
    }

    match snapshot.gpu_temperature {
        Some(temp) => println!("AMD GPU: {:.1}°C", temp),
        None => println!("GPU temperature unavailable"),
    }

    match snapshot.cooling_mode {
        Some(CoolingMode::Unknown(value)) => {
            println!("Unknown cooling mode: {}", value);
        }

        Some(mode) => println!("Cooling mode: {:?}", mode),

        None => println!("Cooling mode unavailable"),
    }

    println!("\nCooling fans:");

    if snapshot.fans.is_empty() {
        println!("No supported fans detected");
    }

    for fan in &snapshot.fans {
        println!("Fan {}: {} RPM", fan.id, fan.rpm);

        match fan.max_rpm {
            Some(max) => {
                println!("  Reported maximum: {} RPM", max);
            }

            None => println!("  Maximum RPM unavailable"),
        }
    }

    for warning in &snapshot.warnings {
        eprintln!("Warning: {}", warning);
    }

    Ok(())
}
