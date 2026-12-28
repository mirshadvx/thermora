use std::env;
use std::io;
use std::ops::ControlFlow;
use std::path::Path;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use thermora_core::BackendStatus;
use thermora_core::History;
use thermora_core::SensorValue;
use thermora_core::{CoolingController, CoolingRequest, FanLimits, FanTarget, SimulatedController};
use thermora_core::{CoolingMode, HardwareMonitor};
use thermora_core::{FanActivity, MetricId, observe_fan, observe_fan_pair};
use thermora_core::{MetricHistoryStore, MetricKind};
use thermora_core::{RecoveryEvent, RecoveryMachine};
use thermora_core::{SamplingConfig, TelemetryEngine};
use thermora_hardware::HwmonMonitor;
use thermora_hardware::NvidiaMonitor;
use thermora_hardware::discover_controls;
use thermora_hardware::identify_system;
use thermora_hardware::normalize;
use thermora_hardware::probe_hp;
use thermora_hardware::{BackendSample, NvidiaPolicy, UnifiedMonitor};
use thermora_hardware::{SamplingFrame, collect_frame};

use thermora_hardware::nvidia::NvidiaDeviceSample;

fn main() -> io::Result<()> {
    match env::args().nth(1).as_deref() {
        Some("sensors") => return show_sensors(),

        Some("watch") => return watch_sensors(),

        Some("nvidia") => return show_nvidia(),

        Some("telemetry") => return show_telemetry(),

        Some("daemon-metrics") => return ipc_client::run(),
        Some("metrics") => return show_metrics(),

        Some("stream") => return stream_metrics(),

        Some("simulate-control") => {
            return show_control_simulation();
        }

        Some("capabilities") => {
            return show_capabilities();
        }

        Some("profile") => return show_hardware_profile(),

        Some("simulate-recovery") => return show_recovery_simulation(),

        Some("hp-probe") => return show_hp_probe(),

        Some("simulate-curve") => return simulate_curve(),

        Some("simulate-hysteresis") => return simulate_hysteresis(),

        Some("simulate-transitions") => return simulate_transitions(),

        Some("simulate-profiles") => return simulate_profiles(),

        Some("simulate-engine") => return simulate_engine(),

        Some("help") => return show_help(),

        Some("status") | None => {}

        Some(command) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Unknown command: {command}"),
            ));
        }
    }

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

fn show_sensors() -> io::Result<()> {
    let frame = collect_frame(Path::new("/sys/class/hwmon"))?;

    print_frame(&frame);

    Ok(())
}

fn print_frame(frame: &SamplingFrame) {
    println!("========== THERMORA SENSORS ==========");

    for device in &frame.devices {
        println!("\nDevice: {}", device.name);
        println!("Path: {}", device.path.display());

        if let Some(identity) = device
            .readings
            .first()
            .and_then(|reading| reading.identity.as_ref())
        {
            println!(
                "Identity: {} ({})",
                identity.device.location.display(),
                identity.device.hwmon_name
            );
        } else {
            println!("Identity: unavailable");
        }

        for reading in &device.readings {
            let sensor = &reading.descriptor;

            let label = sensor.label.as_deref().unwrap_or("Unlabeled");

            match &reading.value {
                Ok(SensorValue::TemperatureCelsius(value)) => {
                    println!("  Temperature {} ({label}): {value:.1}°C", sensor.channel);
                }

                Ok(SensorValue::FanRpm(value)) => {
                    println!("  Fan {} ({label}): {value} RPM", sensor.channel);
                }

                Err(err) => {
                    eprintln!("  Sensor {} ({label}): unavailable - {err}", sensor.channel);
                }
            }
        }
    }

    for warning in &frame.warnings {
        eprintln!("Warning: {warning}");
    }

    println!("\nCollection time: {:.2?}", frame.collection_duration);
}

fn show_capabilities() -> io::Result<()> {
    let report = discover_controls(Path::new("/sys/class/hwmon"))?;

    println!("========== THERMORA CAPABILITIES ==========");

    for device in report.devices {
        if device.interfaces.is_empty() {
            continue;
        }

        println!("\nDevice: {}", device.device_name);
        println!("Path: {}", device.device_path.display());

        for interface in device.interfaces {
            println!("  {:?} - Channel {}", interface.kind, interface.channel);

            println!("    Path: {}", interface.path.display());

            println!("    Owner writable: {}", interface.owner_writable);

            println!("    Validation: Unverified");
        }
    }

    for warning in report.warnings {
        eprintln!("Warning: {warning}");
    }

    println!("\nManual hardware control is disabled.");

    Ok(())
}

fn watch_sensors() -> io::Result<()> {
    let interval = Duration::from_secs(2);
    let root = Path::new("/sys/class/hwmon");

    let mut history: History<SamplingFrame> = History::new(5).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "History capacity must be greater than zero",
        )
    })?;

    println!("Thermora live monitoring started.");
    println!("Press Ctrl+C to stop.");

    for sample_number in 1..=10 {
        let frame = collect_frame(root)?;

        println!("\n========== SAMPLE {sample_number} ==========");

        print_frame(&frame);

        let removed = history.push(frame);

        println!("History buffer: {}/{}", history.len(), history.capacity());

        if removed.is_some() {
            println!("Oldest sample removed.");
        }

        if sample_number < 10 {
            thread::sleep(interval);
        }
    }

    println!("\n========== SESSION SUMMARY ==========");

    println!("Samples retained: {}", history.len());

    if let Some(latest) = history.latest() {
        println!("Latest collection time: {:.2?}", latest.collection_duration);
    }

    if !history.is_empty() {
        let total_duration: f64 = history
            .iter()
            .map(|frame| frame.collection_duration.as_secs_f64())
            .sum();

        let average_ms = total_duration / history.len() as f64 * 1000.0;

        println!("Average retained collection time: {average_ms:.2} ms");
    }

    println!("\nMonitoring session completed.");

    Ok(())
}

fn print_nvidia_devices(devices: &[NvidiaDeviceSample]) {
    if devices.is_empty() {
        println!("No NVIDIA GPUs detected.");
        return;
    }

    for device in devices {
        println!("GPU index: {}", device.index);

        match &device.reading {
            Ok(reading) => {
                match &reading.name {
                    Ok(name) => println!("  Name: {name}"),
                    Err(err) => {
                        println!("  Name unavailable: {err}");
                    }
                }

                match &reading.uuid {
                    Ok(uuid) => println!("  UUID: {uuid}"),
                    Err(err) => {
                        println!("  UUID unavailable: {err}");
                    }
                }

                match &reading.temperature_celsius {
                    Ok(temp) => {
                        println!("  Temperature: {temp}°C");
                    }
                    Err(err) => {
                        println!("  Temperature unavailable: {err}");
                    }
                }
            }

            Err(err) => {
                println!("  GPU unavailable: {err}");
            }
        }

        println!();
    }
}

fn show_nvidia() -> io::Result<()> {
    println!("========== THERMORA NVIDIA ==========");
    println!("Note: GPU queries may wake a suspended GPU.");
    println!();

    let monitor = NvidiaMonitor::new()
        .map_err(|err| io::Error::other(format!("NVIDIA NVML initialization failed: {err}")))?;

    let devices = monitor
        .sample()
        .map_err(|err| io::Error::other(format!("NVIDIA device discovery failed: {err}")))?;

    print_nvidia_devices(&devices);

    Ok(())
}

fn show_metrics() -> io::Result<()> {
    let args: Vec<String> = env::args().skip(2).collect();

    let policy = match args.as_slice() {
        [] => NvidiaPolicy::Disabled,

        [flag] if flag == "--nvidia" => NvidiaPolicy::Explicit,

        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Usage: thermora metrics [--nvidia]",
            ));
        }
    };

    let monitor = UnifiedMonitor::new(PathBuf::from("/sys/class/hwmon"), policy);

    let raw_frame = monitor.sample();
    let frame = normalize(&raw_frame);

    println!("========== THERMORA METRICS ==========");
    println!();

    println!("Hwmon: {:?}", frame.hwmon_status);
    println!("NVIDIA: {:?}", frame.nvidia_status);
    println!();

    for metric in &frame.metrics {
        print!(
            "[{:?}] {} / {}: ",
            metric.source, metric.device_name, metric.label
        );

        match &metric.value {
            Ok(SensorValue::TemperatureCelsius(temp)) => {
                println!("{temp:.1}°C");
            }

            Ok(SensorValue::FanRpm(rpm)) => {
                println!("{rpm} RPM");
            }

            Err(err) => {
                println!("Unavailable ({err})");
            }
        }

        if metric.id.is_none() {
            println!("  Stable identity unavailable");
        }
    }

    if !frame.warnings.is_empty() {
        println!();
        println!("Warnings:");

        for warning in &frame.warnings {
            println!("  - {warning}");
        }
    }

    println!();
    println!("Total metrics: {}", frame.metrics.len());

    println!("Collection time: {:.2?}", frame.collection_duration);

    if matches!(&frame.hwmon_status, BackendStatus::Failed(_))
        || matches!(&frame.nvidia_status, BackendStatus::Failed(_))
    {
        return Err(io::Error::other("One or more telemetry backends failed"));
    }

    Ok(())
}

fn stream_usage_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Usage: thermora stream [--nvidia] \
         [--count 1-3600] \
         [--interval-ms 250-60000]",
    )
}

fn stream_metrics() -> io::Result<()> {
    let mut args = env::args().skip(2);

    let mut count = 10usize;
    let mut interval_ms = 2000u64;
    let mut policy = NvidiaPolicy::Disabled;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--nvidia" => {
                policy = NvidiaPolicy::Explicit;
            }

            "--count" => {
                count = args
                    .next()
                    .and_then(|value| value.parse().ok())
                    .ok_or_else(stream_usage_error)?;
            }

            "--interval-ms" => {
                interval_ms = args
                    .next()
                    .and_then(|value| value.parse().ok())
                    .ok_or_else(stream_usage_error)?;
            }

            _ => return Err(stream_usage_error()),
        }
    }

    if !(1..=3600).contains(&count) || !(250..=60000).contains(&interval_ms) {
        return Err(stream_usage_error());
    }

    let config = SamplingConfig::new(Duration::from_millis(interval_ms), count)
        .ok_or_else(stream_usage_error)?;

    let monitor = UnifiedMonitor::new(PathBuf::from("/sys/class/hwmon"), policy);

    let mut engine = TelemetryEngine::new(monitor, config);

    println!("========== THERMORA STREAM ==========");
    println!("Samples: {count}");
    println!("Interval: {interval_ms} ms");

    if policy == NvidiaPolicy::Explicit {
        println!(
            "NVIDIA enabled. GPU queries may \
             affect GPU suspension and battery life."
        );
    }

    let mut history = MetricHistoryStore::new(300, 256).expect("Valid history configuration");

    let mut had_backend_failure = false;

    let stats = engine.run(|number, frame| {
        let report = history.record(&frame);

        if report.unidentified > 0 || report.duplicates > 0 || report.capacity_rejected > 0 {
            println!(
                "History skipped: {} unidentified, \
                 {} duplicate, {} capacity-rejected",
                report.unidentified, report.duplicates, report.capacity_rejected
            );
        }

        println!();
        println!("--- Sample {number}/{count} ---");

        println!("Hwmon: {:?}", frame.hwmon_status);
        println!("NVIDIA: {:?}", frame.nvidia_status);

        if matches!(&frame.hwmon_status, BackendStatus::Failed(_))
            || matches!(&frame.nvidia_status, BackendStatus::Failed(_))
        {
            had_backend_failure = true;
        }

        for metric in &frame.metrics {
            print!(
                "[{:?}] {} / {}: ",
                metric.source, metric.device_name, metric.label
            );

            match &metric.value {
                Ok(SensorValue::TemperatureCelsius(temp)) => {
                    println!("{temp:.1}°C");
                }

                Ok(SensorValue::FanRpm(rpm)) => {
                    println!("{rpm} RPM");
                }

                Err(err) => {
                    println!("Unavailable ({err})");
                }
            }
        }

        for warning in &frame.warnings {
            println!("Warning: {warning}");
        }

        println!("Collection: {:.2?}", frame.collection_duration);

        ControlFlow::Continue(())
    });

    println!();
    println!("========== SESSION SUMMARY ==========");
    println!("Samples collected: {}", stats.samples);
    println!("Sampling overruns: {}", stats.overruns);
    println!("Stopped early: {}", stats.stopped_early);

    print_history_summary(&history);

    print_cooling_diagnostics(&history);

    if had_backend_failure {
        return Err(io::Error::other(
            "A telemetry backend failed during monitoring",
        ));
    }

    Ok(())
}

fn print_history_summary(history: &MetricHistoryStore) {
    println!();
    println!("========== SENSOR HISTORY ==========");
    println!("Tracked metrics: {}", history.len());

    let mut timelines: Vec<_> = history.iter().collect();

    timelines.sort_by(|(_, left), (_, right)| {
        left.device_name
            .cmp(&right.device_name)
            .then(left.label.cmp(&right.label))
    });

    for (_, timeline) in timelines {
        let summary = timeline.summary();

        let unit = match timeline.kind {
            MetricKind::Temperature => "°C",
            MetricKind::FanSpeed => "RPM",
        };

        println!();
        println!(
            "[{:?}] {} / {}",
            timeline.source, timeline.device_name, timeline.label
        );

        println!("  Retained: {}", timeline.points().len());

        println!("  Valid: {}", summary.valid);
        println!("  Missing: {}", summary.missing);
        println!("  Unavailable: {}", summary.unavailable);

        if let Some(min) = summary.minimum {
            println!("  Minimum: {min:.1} {unit}");
        }

        if let Some(max) = summary.maximum {
            println!("  Maximum: {max:.1} {unit}");
        }

        if let Some(avg) = summary.average {
            println!("  Average: {avg:.1} {unit}");
        }

        if timeline.kind == MetricKind::FanSpeed {
            println!("  Zero-RPM samples: {}/{}", summary.zero_rpm, summary.valid);
        }
    }
}

fn find_unique_hwmon_metric<'a>(
    history: &'a MetricHistoryStore,
    driver_name: &str,
    metric_kind: MetricKind,
    metric_channel: u32,
) -> Option<&'a MetricId> {
    let mut candidates = history.iter().filter_map(|(id, _)| match id {
        MetricId::Hwmon {
            driver,
            kind,
            channel,
            ..
        } if driver == driver_name && *kind == metric_kind && *channel == metric_channel => {
            Some(id)
        }

        _ => None,
    });

    let first = candidates.next()?;

    if candidates.next().is_some() {
        None
    } else {
        Some(first)
    }
}

fn print_cooling_diagnostics(history: &MetricHistoryStore) {
    println!();
    println!("========== COOLING DIAGNOSTICS ==========");

    for (_, timeline) in history.iter() {
        let Some(observation) = observe_fan(timeline) else {
            continue;
        };

        let activity = match observation.activity {
            FanActivity::NoValidData => "Insufficient valid telemetry",

            FanActivity::ZeroOnly => "Zero RPM in all valid samples",

            FanActivity::NonZeroOnly => "Running in all valid samples",

            FanActivity::Mixed => "Intermittent fan activity",
        };

        println!();
        println!("{} / {}", timeline.device_name, timeline.label);

        println!("  Activity: {activity}");
        println!("  Valid samples: {}", observation.valid);
        println!("  Missing: {}", observation.missing);
        println!("  Unavailable: {}", observation.unavailable);

        println!("  Zero RPM: {}/{}", observation.zero_rpm, observation.valid);
    }

    let first = find_unique_hwmon_metric(history, "hp", MetricKind::FanSpeed, 1);

    let second = find_unique_hwmon_metric(history, "hp", MetricKind::FanSpeed, 2);

    let cpu = find_unique_hwmon_metric(history, "k10temp", MetricKind::Temperature, 1);

    let (Some(first), Some(second), Some(cpu)) = (first, second, cpu) else {
        println!();
        println!(
            "HP fan-pair diagnostics unavailable: \
             required sensors missing or ambiguous."
        );

        return;
    };

    let Some(observation) = observe_fan_pair(history, first, second, cpu) else {
        println!("Fan-pair diagnostics unavailable.");
        return;
    };

    println!();
    println!("--- HP fan-pair observation ---");

    println!("Matched fan samples: {}", observation.matched_samples);

    println!("Both running: {}", observation.both_running);

    println!("Both zero: {}", observation.both_zero);

    println!("Fan 1 only: {}", observation.first_only);

    println!("Fan 2 only: {}", observation.second_only);

    if let (Some(min), Some(max)) = (
        observation.first_only_temperature_min,
        observation.first_only_temperature_max,
    ) {
        println!(
            "CPU temperature while only Fan 1 ran: \
             {min:.1}-{max:.1}°C"
        );

        println!(
            "Correlated temperature samples: {}",
            observation.first_only_temperature_samples
        );
    }

    println!();
    println!(
        "These observations do not establish \
         a physical fan failure."
    );

    println!("Manual hardware control remains disabled.");
}

fn show_control_simulation() -> io::Result<()> {
    println!("========== THERMORA CONTROL SIMULATION ==========");
    println!("No physical hardware access.");

    let mut controller = SimulatedController::new(vec![
        FanLimits {
            channel: 1,
            minimum_rpm: 1000,
            maximum_rpm: 4300,
            step_rpm: 100,
        },
        FanLimits {
            channel: 2,
            minimum_rpm: 1000,
            maximum_rpm: 4100,
            step_rpm: 100,
        },
    ])
    .map_err(|err| io::Error::other(format!("{err:?}")))?;

    println!("Initial state: {:?}", controller.requested_state());

    let requests = [
        CoolingRequest::Manual(vec![
            FanTarget {
                channel: 1,
                rpm: 2800,
            },
            FanTarget {
                channel: 2,
                rpm: 2500,
            },
        ]),
        CoolingRequest::Manual(vec![
            FanTarget {
                channel: 1,
                rpm: 9000,
            },
            FanTarget { channel: 2, rpm: 0 },
        ]),
        CoolingRequest::Maximum,
        CoolingRequest::Automatic,
    ];

    for request in requests {
        println!();
        println!("Request: {request:?}");

        match controller.submit(request) {
            Ok(()) => println!("Result: Accepted"),

            Err(err) => {
                println!("Result: Rejected ({err:?})");
            }
        }

        println!("State: {:?}", controller.requested_state());
    }

    println!();
    println!("Simulation completed.");
    println!("Physical hardware control remains disabled.");

    Ok(())
}

fn print_rpm_reading(label: &str, reading: &io::Result<u32>) {
    match reading {
        Ok(rpm) => {
            println!("  {label}: {rpm} RPM");
        }

        Err(err) => {
            println!("  {label}: Unavailable ({err})");
        }
    }
}

fn show_hp_probe() -> io::Result<()> {
    let probe = probe_hp(Path::new("/sys/class/hwmon"))?;

    println!("========== THERMORA HP BACKEND ==========");
    println!("Read-only hardware probe.");

    println!();
    println!("Hwmon path: {}", probe.path.display());

    println!("Stable location: {}", probe.identity.location.display());

    println!("Reported mode: {:?}", probe.reported_mode);

    for fan in &probe.fans {
        println!();
        println!("Fan {}", fan.channel);

        print_rpm_reading("Current speed", &fan.current_rpm);

        print_rpm_reading("Reported maximum", &fan.reported_max_rpm);

        print_rpm_reading("Target readback", &fan.target_rpm);
    }

    for warning in &probe.warnings {
        println!("Warning: {warning}");
    }

    println!();
    println!("Firmware recovery: Unverified");
    println!("Physical control: Blocked");

    Ok(())
}

fn simulate_curve() -> std::io::Result<()> {
    use thermora_core::{CurvePoint, FanCurve};

    let curve = FanCurve::new(vec![
        CurvePoint {
            temperature_mc: 30_000,
            demand_percent: 25,
        },
        CurvePoint {
            temperature_mc: 40_000,
            demand_percent: 30,
        },
        CurvePoint {
            temperature_mc: 60_000,
            demand_percent: 55,
        },
        CurvePoint {
            temperature_mc: 80_000,
            demand_percent: 100,
        },
    ])
    .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("{err:?}")))?;

    println!("========== THERMORA FAN CURVE ==========");
    println!("Simulation only. No hardware access.");
    println!();

    println!("{:<16} {:>15}", "Temperature", "Cooling demand");
    println!("--------------------------------");

    for temperature in (20..=90).step_by(5) {
        let demand = curve.evaluate(temperature * 1000);

        println!("{temperature:>3}°C {:>25}%", demand);
    }

    println!();
    println!("Physical hardware control remains disabled.");

    Ok(())
}

fn simulate_hysteresis() -> std::io::Result<()> {
    use std::{io, time::Duration};

    use thermora_core::Hysteresis;

    let mut hysteresis = Hysteresis::new(5, Duration::from_secs(3))
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, format!("{err:?}")))?;

    let samples = [
        (0, 55),
        (1, 57),
        (2, 54),
        (3, 50),
        (4, 54),
        (5, 50),
        (6, 49),
        (7, 48),
        (8, 48),
        (9, 75),
    ];

    println!("========== THERMORA HYSTERESIS ==========");
    println!("Simulation only. No hardware access.");
    println!("Decrease threshold: 5 percentage points");
    println!("Decrease hold: 3 seconds");
    println!();

    println!(
        "{:<8} {:<12} {:<12} Reason",
        "Time", "Requested", "Stabilized"
    );

    println!("----------------------------------------------------------");

    for (seconds, demand) in samples {
        let decision = hysteresis
            .update(demand, Duration::from_secs(seconds))
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, format!("{err:?}")))?;

        println!(
            "{:<8} {:<12} {:<12} {:?}",
            format!("{seconds}s"),
            format!("{}%", decision.requested_percent),
            format!("{}%", decision.stabilized_percent),
            decision.reason,
        );
    }

    println!();
    println!("Physical hardware control remains disabled.");

    Ok(())
}

fn simulate_transitions() -> std::io::Result<()> {
    use std::{io, time::Duration};

    use thermora_core::{Hysteresis, RateLimiter};

    let mut hysteresis = Hysteresis::new(5, Duration::from_secs(3))
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, format!("{err:?}")))?;

    let mut limiter = RateLimiter::new(2, Duration::from_secs(3))
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, format!("{err:?}")))?;

    let samples = [
        (0, 55),
        (1, 57),
        (2, 54),
        (3, 50),
        (4, 54),
        (5, 50),
        (6, 49),
        (7, 48),
        (8, 48),
        (9, 48),
        (10, 48),
        (11, 48),
        (12, 48),
        (13, 75),
    ];

    println!("========== THERMORA TRANSITIONS ==========");
    println!("Simulation only. No hardware access.");
    println!();

    println!(
        "{:<8} {:<12} {:<12} {:<12} Reason",
        "Time", "Requested", "Hysteresis", "Output"
    );

    println!("----------------------------------------------------------------");

    for (seconds, demand) in samples {
        let timestamp = Duration::from_secs(seconds);

        let stabilized = hysteresis
            .update(demand, timestamp)
            .map_err(|err| io::Error::other(format!("{err:?}")))?;

        let limited = limiter
            .update(stabilized.stabilized_percent, timestamp)
            .map_err(|err| io::Error::other(format!("{err:?}")))?;

        println!(
            "{:<8} {:<12} {:<12} {:<12} {:?}",
            format!("{seconds}s"),
            format!("{demand}%"),
            format!("{}%", stabilized.stabilized_percent),
            format!("{}%", limited.output_percent),
            limited.reason,
        );
    }

    println!();
    println!("Physical hardware control remains disabled.");

    Ok(())
}

fn simulate_profiles() -> std::io::Result<()> {
    use std::{io, path::PathBuf};

    use thermora_core::{CoolingPreset, CoolingProfile, MetricId, MetricKind};

    let cpu_id = MetricId::Hwmon {
        location: PathBuf::from("/simulated/cpu"),
        driver: String::from("k10temp"),
        kind: MetricKind::Temperature,
        channel: 1,
    };

    let gpu_id = MetricId::Nvidia {
        uuid: String::from("simulated-gpu"),
        kind: MetricKind::Temperature,
    };

    println!("========== THERMORA PROFILES ==========");
    println!("Simulation only. No hardware access.");
    println!();

    let automatic = CoolingProfile::default();

    println!("Default profile: {:?}", automatic.kind());

    println!("Automatic profile: Firmware-managed");
    println!();

    for preset in [
        CoolingPreset::Silent,
        CoolingPreset::Balanced,
        CoolingPreset::Performance,
    ] {
        let profile = CoolingProfile::simulated_preset(preset, cpu_id.clone(), gpu_id.clone())
            .map_err(|err| io::Error::other(format!("{err:?}")))?;

        let managed = profile
            .managed()
            .ok_or_else(|| io::Error::other("Expected managed profile"))?;

        let rules = managed.policy().rules();
        let settings = managed.transitions();

        println!("--- {:?} ---", profile.kind());

        println!("Hysteresis threshold: {} pp", settings.decrease_threshold());

        println!("Decrease hold: {:?}", settings.decrease_hold());

        println!("Decrease rate: {} pp/s", settings.decrease_rate());

        println!();

        println!("{:<14} {:<12} {:<12} Final", "Temperature", "CPU", "GPU");

        for temperature in [40, 50, 60, 70, 80] {
            let cpu = rules[0].curve.evaluate(temperature * 1000);

            let gpu = rules[1].curve.evaluate(temperature * 1000);

            let demand = cpu.max(gpu);

            println!(
                "{:<14} {:<12} {:<12} {}%",
                format!("{temperature}°C"),
                format!("{cpu}%"),
                format!("{gpu}%"),
                demand,
            );
        }

        println!();
    }

    println!("Physical hardware control remains disabled.");

    Ok(())
}

fn simulate_engine() -> std::io::Result<()> {
    use std::{
        io,
        path::PathBuf,
        time::{Duration, UNIX_EPOCH},
    };

    use thermora_core::{
        BackendStatus, CoolingPreset, CoolingProfile, MetricId, MetricKind, MetricReading,
        SensorThermalLimits, SensorValue, SessionConfig, SessionOutcome, SimulatedControlSession,
        TelemetryFrame, TelemetrySource,
    };

    let cpu_id = MetricId::Hwmon {
        location: PathBuf::from("/simulated/cpu"),
        driver: String::from("k10temp"),
        kind: MetricKind::Temperature,
        channel: 1,
    };

    let gpu_id = MetricId::Nvidia {
        uuid: String::from("simulated-gpu"),
        kind: MetricKind::Temperature,
    };

    let profile =
        CoolingProfile::simulated_preset(CoolingPreset::Balanced, cpu_id.clone(), gpu_id.clone())
            .map_err(|err| io::Error::other(format!("{err:?}")))?;

    let limits = vec![
        SensorThermalLimits {
            metric_id: cpu_id.clone(),
            minimum_mc: 0,
            maximum_mc: 100_000,
            critical_mc: 75_000,
        },
        SensorThermalLimits {
            metric_id: gpu_id.clone(),
            minimum_mc: 0,
            maximum_mc: 100_000,
            critical_mc: 70_000,
        },
    ];

    let config = SessionConfig {
        lease: Duration::from_secs(30),
        max_frame_age: Duration::from_secs(2),
        max_collection_duration: Duration::from_millis(500),
    };

    let mut session = SimulatedControlSession::new(profile, limits, config)
        .map_err(|err| io::Error::other(format!("{err:?}")))?;

    let samples = [
        (0, 50.0, Some(50.0)),
        (1, 60.0, Some(60.0)),
        (2, 75.0, Some(60.0)),
        (3, 55.0, Some(50.0)),
        (4, 55.0, Some(50.0)),
        (5, 55.0, Some(50.0)),
        (6, 55.0, Some(50.0)),
        (7, 55.0, Some(50.0)),
        (8, 55.0, None),
    ];

    println!("========== THERMORA CONTROL ENGINE ==========");

    println!("Simulation only. No hardware access.");

    println!("Profile: Balanced");
    println!();

    println!(
        "{:<8} {:<8} {:<8} {:<8} Status",
        "Time", "Raw", "Stable", "Output"
    );

    for (seconds, cpu, gpu) in samples {
        let mut metrics = vec![MetricReading {
            id: Some(cpu_id.clone()),
            source: TelemetrySource::Hwmon,
            device_name: String::from("Simulated CPU"),
            label: String::from("Temperature"),
            kind: MetricKind::Temperature,
            value: Ok(SensorValue::TemperatureCelsius(cpu)),
        }];

        if let Some(temperature) = gpu {
            metrics.push(MetricReading {
                id: Some(gpu_id.clone()),
                source: TelemetrySource::Nvidia,
                device_name: String::from("Simulated GPU"),
                label: String::from("Temperature"),
                kind: MetricKind::Temperature,
                value: Ok(SensorValue::TemperatureCelsius(temperature)),
            });
        }

        let sampled_at = UNIX_EPOCH + Duration::from_secs(100 + seconds);

        let frame = TelemetryFrame {
            sampled_at,
            collection_duration: Duration::from_millis(100),

            hwmon_status: BackendStatus::Ready,
            nvidia_status: BackendStatus::Ready,

            metrics,
            warnings: Vec::new(),
        };

        let outcome = session
            .process(
                &frame,
                sampled_at + Duration::from_millis(100),
                Duration::from_secs(seconds),
            )
            .map_err(|err| io::Error::other(format!("{err:?}")))?;

        match outcome {
            SessionOutcome::Demand {
                raw_percent,
                stabilized_percent,
                output_percent,
                emergency,
                ..
            } => {
                session
                    .acknowledge_command(Ok(()))
                    .map_err(|err| std::io::Error::other(format!("{err:?}")))?;

                println!(
                    "{:<8} {:<8} {:<8} {:<8} {}",
                    format!("{seconds}s"),
                    format!("{raw_percent}%"),
                    format!("{stabilized_percent}%"),
                    format!("{output_percent}%"),
                    if emergency { "Emergency" } else { "Normal" }
                );
            }

            SessionOutcome::Stopped { reason, action } => {
                println!();
                println!("Session stopped: {reason:?}");
                println!("Recovery action: {action:?}");

                // Synthetic acknowledgment and verification.
                let acknowledgment = session
                    .acknowledge_automatic(true)
                    .map_err(|err| io::Error::other(format!("{err:?}")))?;

                println!("Simulated acknowledgment: {acknowledgment:?}");

                let verification = session
                    .verify_recovery(true)
                    .map_err(|err| io::Error::other(format!("{err:?}")))?;

                println!("Simulated verification: {verification:?}");

                break;
            }

            SessionOutcome::Locked => break,
        }
    }

    println!();

    println!("Final recovery state: {:?}", session.recovery().state());

    println!("Session locked: {}", session.is_locked());

    println!("Physical hardware control remains disabled.");

    Ok(())
}

fn show_help() -> io::Result<()> {
    println!("Usage: thermora <command>");
    println!();
    println!("Commands:");

    for line in [
        "  status              Show hardware status",
        "  sensors             Show hwmon sensors",
        "  capabilities        Show control interfaces",
        "  watch               Watch sensor samples",
        "  nvidia              Show NVIDIA GPUs",
        "  telemetry           Show one telemetry sample",
        "  metrics [--nvidia]  Show normalized metrics",
        "  stream [--nvidia]   Stream telemetry samples",
        "  simulate-control    Simulate cooling control",
        "  simulate-curve      Simulate fan curve",
        "  simulate-hysteresis Simulate cooling hysteresis",
        "  simulate-transitions Simulate demand transitions",
        "  simulate-profiles   Simulate cooling profiles",
        "  simulate-engine     Simulate control engine",
        "  simulate-recovery   Simulate recovery states",
        "  profile             Show hardware profile",
        "  hp-probe            Probe HP fan channels",
        "  help                Show this help",
    ] {
        println!("{line}");
    }

    Ok(())
}

fn show_recovery_simulation() -> io::Result<()> {
    use RecoveryEvent as Event;

    println!("========== THERMORA RECOVERY SIMULATION ==========");
    println!("Simulation only. No hardware access.");

    let scenarios = [
        (
            "Telemetry failure with verified recovery",
            vec![
                Event::StartOverride,
                Event::OverrideAccepted,
                Event::TelemetryLost,
                Event::AutomaticAccepted,
                Event::RecoveryVerified,
            ],
        ),
        (
            "Firmware recovery failure",
            vec![
                Event::StartOverride,
                Event::OverrideAccepted,
                Event::LeaseExpired,
                Event::AutomaticFailed,
            ],
        ),
    ];

    for (name, events) in scenarios {
        let mut machine = RecoveryMachine::default();

        println!();
        println!("--- {name} ---");

        for event in events {
            let action = machine
                .apply(event)
                .map_err(|err| io::Error::other(format!("{err:?}")))?;

            println!("Event: {event:?}");
            println!("Action: {action:?}");
            println!("State: {:?}", machine.state());
            println!();
        }

        println!("Final state: {:?}", machine.state());
    }

    println!();
    println!("Physical hardware control remains disabled.");

    Ok(())
}

fn show_hardware_profile() -> io::Result<()> {
    let report = identify_system(Path::new("/sys"));

    let identity = &report.identity;

    println!("========== THERMORA HARDWARE PROFILE ==========");

    println!(
        "Manufacturer: {}",
        identity.vendor.as_deref().unwrap_or("Unavailable")
    );

    println!(
        "Product: {}",
        identity.product_name.as_deref().unwrap_or("Unavailable")
    );

    println!(
        "Motherboard: {}",
        identity.board_name.as_deref().unwrap_or("Unavailable")
    );

    println!(
        "BIOS: {}",
        identity.bios_version.as_deref().unwrap_or("Unavailable")
    );

    println!(
        "Driver srcversion: {}",
        identity
            .driver_srcversion
            .as_deref()
            .unwrap_or("Unavailable")
    );

    println!("Forced fan control: {:?}", identity.forced_fan_control);

    println!();
    println!("Matched profile: {:?}", report.profile);

    println!();
    println!("Control status: BLOCKED");

    println!();
    println!("Control blockers:");

    for blocker in report.blockers() {
        println!("  - {blocker:?}");
    }

    for warning in &report.warnings {
        println!("Warning: {warning}");
    }

    println!();
    println!("Monitoring mode remains available.");

    Ok(())
}

fn show_telemetry() -> io::Result<()> {
    let args: Vec<String> = env::args().skip(2).collect();

    let policy = match args.as_slice() {
        [] => NvidiaPolicy::Disabled,

        [flag] if flag == "--nvidia" => NvidiaPolicy::Explicit,

        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Usage: thermora telemetry [--nvidia]",
            ));
        }
    };

    let monitor = UnifiedMonitor::new(PathBuf::from("/sys/class/hwmon"), policy);

    let frame = monitor.sample();

    println!("========== THERMORA TELEMETRY ==========");
    println!();

    println!("--- HWMON BACKEND ---");

    match &frame.hwmon {
        BackendSample::Ready(sample) => {
            print_frame(sample);
        }

        BackendSample::Failed(reason) => {
            println!("Hwmon unavailable: {reason}");
        }

        BackendSample::Disabled => {
            println!("Hwmon monitoring disabled.");
        }
    }

    println!();
    println!("--- NVIDIA BACKEND ---");

    match &frame.nvidia {
        BackendSample::Ready(devices) => {
            print_nvidia_devices(devices);
        }

        BackendSample::Failed(reason) => {
            println!("NVIDIA unavailable: {reason}");
        }

        BackendSample::Disabled => {
            println!("NVIDIA monitoring disabled.");
            println!("Use --nvidia to enable it.");
        }
    }

    println!();
    println!("Total collection time: {:.2?}", frame.collection_duration);

    let backend_failed = matches!(&frame.hwmon, BackendSample::Failed(_))
        || matches!(&frame.nvidia, BackendSample::Failed(_));

    if backend_failed {
        return Err(io::Error::other("One or more telemetry backends failed"));
    }

    Ok(())
}

mod ipc_client;
