use std::path::PathBuf;

use clap::Parser;

use thermora_daemon::{DaemonConfig, SharedState, ipc::serve_session_bus, runtime::run_runtime};

use thermora_hardware::{NvidiaPolicy, UnifiedMonitor};

use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(version, about = "Thermora Linux thermal monitoring daemon")]
struct Args {
    /// Load configuration from a TOML file.
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Validate configuration without starting the daemon.
    #[arg(long)]
    check_config: bool,

    /// Expose the read-only API on the user session bus
    #[arg(long)]
    session_bus: bool,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();

    let settings = match args.config.as_deref() {
        Some(path) => DaemonConfig::load(path)?,

        None => DaemonConfig::default(),
    };

    if args.check_config {
        println!("Configuration is valid.");
        println!("{settings:#?}");

        return Ok(());
    }

    let filter = match std::env::var("RUST_LOG") {
        Ok(value) => EnvFilter::try_new(value)?,

        Err(std::env::VarError::NotPresent) => EnvFilter::new(settings.log_level()),

        Err(error) => return Err(error.into()),
    };

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        pid = std::process::id(),
        "Thermora daemon starting"
    );

    tracing::info!("Read-only monitoring mode. Hardware control disabled.");

    tracing::info!(
        sampling_interval = ?settings.sampling_interval(),
        nvidia_enabled = settings.nvidia_enabled(),
        history_points = settings.history_points_per_metric(),
        max_metrics = settings.max_metrics(),
        default_profile = settings.default_profile(),
        "Configuration loaded"
    );

    let state = SharedState::new(&settings)?;

    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;

    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;

    let _dbus_connection = if args.session_bus {
        let connection = serve_session_bus(state.clone()).await?;

        tracing::info!(
            service = thermora_ipc::SERVICE_NAME,
            interface = thermora_ipc::INTERFACE_NAME,
            object_path = thermora_ipc::OBJECT_PATH,
            "D-Bus session API started"
        );

        Some(connection)
    } else {
        None
    };

    let nvidia_policy = if settings.nvidia_enabled() {
        NvidiaPolicy::Explicit
    } else {
        NvidiaPolicy::Disabled
    };

    let create_provider =
        move || UnifiedMonitor::new(PathBuf::from("/sys/class/hwmon"), nvidia_policy);

    let shutdown = async {
        tokio::select! {
            _ = interrupt.recv() => {
                tracing::info!("SIGINT received");
            }

            _ = terminate.recv() => {
                tracing::info!("SIGTERM received");
            }
        }
    };

    if let Err(err) = run_runtime(&settings, &state, create_provider, shutdown).await {
        tracing::error!(
            error = %err,
            "Thermora daemon terminated with a runtime failure"
        );

        return Err(err.into());
    }

    tracing::info!("Thermora daemon stopped gracefully");

    Ok(())
}
