use std::{io, time::Duration};
use thermora_ipc::{API_VERSION, TelemetryDto, ThermoraProxy};

pub fn run() -> io::Result<()> {
    if std::env::args_os().count() != 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Usage: thermora daemon-metrics",
        ));
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    let telemetry = runtime.block_on(fetch_telemetry())?;

    println!("========== THERMORA DAEMON METRICS ==========");
    println!("Source: D-Bus");
    println!("Sample: {}", telemetry.sequence);
    println!("Telemetry age: {} ms", telemetry.age_ms);
    println!("Hwmon: {}", telemetry.hwmon.status);
    println!("NVIDIA: {}", telemetry.nvidia.status);

    for backend in [&telemetry.hwmon, &telemetry.nvidia] {
        if !backend.error.is_empty() {
            println!("Backend error: {}", backend.error);
        }
    }

    println!();

    for metric in &telemetry.metrics {
        print!(
            "[{}] {} / {}: ",
            metric.source, metric.device_name, metric.label,
        );

        if !metric.available {
            println!("Unavailable ({})", metric.error);
            continue;
        }

        match metric.kind.as_str() {
            "temperature" => println!("{:.1}°C", metric.value),
            "fan_speed" => println!("{:.0} RPM", metric.value),
            _ => println!("{}", metric.value),
        }
    }

    for warning in &telemetry.warnings {
        println!("Warning: {warning}");
    }

    println!("\nTotal metrics: {}", telemetry.metrics.len());

    Ok(())
}

async fn fetch_telemetry() -> io::Result<TelemetryDto> {
    tokio::time::timeout(Duration::from_secs(3), async {
        let connection = zbus::Connection::session()
            .await
            .map_err(io::Error::other)?;

        let proxy = ThermoraProxy::new(&connection)
            .await
            .map_err(io::Error::other)?;

        let version = proxy.get_api_version().await.map_err(io::Error::other)?;

        if version != API_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("Unsupported API version: {version}"),
            ));
        }

        let (telemetry,) = proxy.get_telemetry().await.map_err(io::Error::other)?;

        Ok(telemetry)
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Thermora daemon request timed out"))?
}
