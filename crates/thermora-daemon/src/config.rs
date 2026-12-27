use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};

use serde::Deserialize;
use thiserror::Error;

const CONFIG_SCHEMA_VERSION: u32 = 1;
const MAX_CONFIG_BYTES: usize = 64 * 1024;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("Cannot read configuration file {path:?}: {source}")]
    Io {
        path: PathBuf,

        #[source]
        source: io::Error,
    },

    #[error("Configuration file exceeds 64 KiB")]
    FileTooLarge,

    #[error("Configuration is not valid UTF-8: {0}")]
    InvalidUtf8(#[from] std::str::Utf8Error),

    #[error("Invalid TOML configuration: {0}")]
    Parse(#[from] toml::de::Error),

    #[error("Unsupported configuration schema version: {0}")]
    UnsupportedSchema(u32),

    #[error("Sampling interval must be between 250 and 60000 milliseconds")]
    InvalidSamplingInterval,

    #[error("Invalid history capacity")]
    InvalidHistoryCapacity,

    #[error("Physical hardware control is not supported yet")]
    HardwareControlDisabled,

    #[error("Unsupported startup profile: {0}")]
    UnsupportedStartupProfile(String),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct TelemetryConfig {
    sampling_interval_ms: u64,
    nvidia_enabled: bool,
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            sampling_interval_ms: 2000,
            nvidia_enabled: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct HistoryConfig {
    points_per_metric: usize,
    max_metrics: usize,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            points_per_metric: 300,
            max_metrics: 256,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LogLevel {
    Error,
    Warn,

    #[default]
    Info,

    Debug,
    Trace,
}

impl LogLevel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LoggingConfig {
    level: LogLevel,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ControlConfig {
    allow_hardware_control: bool,
    default_profile: String,
}

impl Default for ControlConfig {
    fn default() -> Self {
        Self {
            allow_hardware_control: false,
            default_profile: String::from("automatic"),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawConfig {
    schema_version: u32,
    telemetry: TelemetryConfig,
    history: HistoryConfig,
    logging: LoggingConfig,
    control: ControlConfig,
}

impl Default for RawConfig {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            telemetry: TelemetryConfig::default(),
            history: HistoryConfig::default(),
            logging: LoggingConfig::default(),
            control: ControlConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DaemonConfig {
    inner: RawConfig,
}

impl DaemonConfig {
    fn validate(raw: RawConfig) -> Result<Self, ConfigError> {
        if raw.schema_version != CONFIG_SCHEMA_VERSION {
            return Err(ConfigError::UnsupportedSchema(raw.schema_version));
        }

        if !(250..=60_000).contains(&raw.telemetry.sampling_interval_ms) {
            return Err(ConfigError::InvalidSamplingInterval);
        }

        let points = raw.history.points_per_metric;
        let metrics = raw.history.max_metrics;

        if points == 0
            || points > 3600
            || metrics == 0
            || metrics > 1024
            || points.saturating_mul(metrics) > 1_000_000
        {
            return Err(ConfigError::InvalidHistoryCapacity);
        }

        if raw.control.allow_hardware_control {
            return Err(ConfigError::HardwareControlDisabled);
        }

        if raw.control.default_profile != "automatic" {
            return Err(ConfigError::UnsupportedStartupProfile(
                raw.control.default_profile.clone(),
            ));
        }

        Ok(Self { inner: raw })
    }
}

impl DaemonConfig {
    pub fn parse_toml(contents: &str) -> Result<Self, ConfigError> {
        if contents.len() > MAX_CONFIG_BYTES {
            return Err(ConfigError::FileTooLarge);
        }

        let raw: RawConfig = toml::from_str(contents)?;

        Self::validate(raw)
    }

    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let mut bytes = Vec::new();

        File::open(path)
            .and_then(|file| {
                file.take((MAX_CONFIG_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)
            })
            .map_err(|source| ConfigError::Io {
                path: path.to_path_buf(),
                source,
            })?;

        if bytes.len() > MAX_CONFIG_BYTES {
            return Err(ConfigError::FileTooLarge);
        }

        let contents = std::str::from_utf8(&bytes)?;

        Self::parse_toml(contents)
    }
}

impl DaemonConfig {
    pub fn sampling_interval(&self) -> Duration {
        Duration::from_millis(self.inner.telemetry.sampling_interval_ms)
    }

    pub fn nvidia_enabled(&self) -> bool {
        self.inner.telemetry.nvidia_enabled
    }

    pub fn history_points_per_metric(&self) -> usize {
        self.inner.history.points_per_metric
    }

    pub fn max_metrics(&self) -> usize {
        self.inner.history.max_metrics
    }

    pub fn log_level(&self) -> &'static str {
        self.inner.logging.level.as_str()
    }

    pub fn default_profile(&self) -> &str {
        &self.inner.control.default_profile
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provides_safe_defaults() {
        let config = DaemonConfig::default();

        assert_eq!(config.sampling_interval(), Duration::from_secs(2));

        assert!(!config.nvidia_enabled());

        assert_eq!(config.history_points_per_metric(), 300);

        assert_eq!(config.max_metrics(), 256);
        assert_eq!(config.log_level(), "info");
        assert_eq!(config.default_profile(), "automatic");
    }

    #[test]
    fn supports_partial_configuration() {
        let config = DaemonConfig::parse_toml(
            r#"
            [telemetry]
            sampling_interval_ms = 1000
            "#,
        )
        .unwrap();

        assert_eq!(config.sampling_interval(), Duration::from_secs(1));

        assert!(!config.nvidia_enabled());
        assert_eq!(config.log_level(), "info");
    }

    #[test]
    fn reads_custom_configuration() {
        let config = DaemonConfig::parse_toml(
            r#"
            schema_version = 1

            [telemetry]
            sampling_interval_ms = 500
            nvidia_enabled = true

            [history]
            points_per_metric = 600
            max_metrics = 128

            [logging]
            level = "debug"
            "#,
        )
        .unwrap();

        assert_eq!(config.sampling_interval(), Duration::from_millis(500));

        assert!(config.nvidia_enabled());

        assert_eq!(config.history_points_per_metric(), 600);

        assert_eq!(config.max_metrics(), 128);
        assert_eq!(config.log_level(), "debug");
    }

    #[test]
    fn rejects_unknown_fields() {
        for contents in [
            "unknown_setting = true",
            "[telemetry]\nunknown_setting = true",
        ] {
            assert!(matches!(
                DaemonConfig::parse_toml(contents),
                Err(ConfigError::Parse(_))
            ));
        }
    }

    #[test]
    fn rejects_unsupported_schema() {
        assert!(matches!(
            DaemonConfig::parse_toml("schema_version = 2"),
            Err(ConfigError::UnsupportedSchema(2))
        ));
    }

    #[test]
    fn rejects_invalid_sampling_intervals() {
        for interval in [0, 249, 60_001] {
            let contents = format!("[telemetry]\nsampling_interval_ms = {interval}");

            assert!(matches!(
                DaemonConfig::parse_toml(&contents),
                Err(ConfigError::InvalidSamplingInterval)
            ));
        }
    }

    #[test]
    fn rejects_invalid_history_capacity() {
        for contents in [
            "[history]\npoints_per_metric = 0",
            "[history]\nmax_metrics = 1025",
            "[history]\npoints_per_metric = 3600\nmax_metrics = 1024",
        ] {
            assert!(matches!(
                DaemonConfig::parse_toml(contents),
                Err(ConfigError::InvalidHistoryCapacity)
            ));
        }
    }

    #[test]
    fn rejects_invalid_toml() {
        assert!(matches!(
            DaemonConfig::parse_toml("[telemetry"),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn rejects_invalid_logging_level() {
        assert!(matches!(
            DaemonConfig::parse_toml(
                r#"
                [logging]
                level = "invalid"
                "#,
            ),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn rejects_unsupported_hardware_control() {
        assert!(matches!(
            DaemonConfig::parse_toml("[control]\nallow_hardware_control = true"),
            Err(ConfigError::HardwareControlDisabled)
        ));

        assert!(matches!(
            DaemonConfig::parse_toml(
                r#"
                [control]
                default_profile = "performance"
                "#,
            ),
            Err(ConfigError::UnsupportedStartupProfile(_))
        ));
    }

    #[test]
    fn loads_configuration_file() {
        let directory = tempfile::tempdir().unwrap();

        let path = directory.path().join("thermora.toml");

        assert!(matches!(
            DaemonConfig::load(&path),
            Err(ConfigError::Io { .. })
        ));

        std::fs::write(&path, "[telemetry]\nsampling_interval_ms = 1000").unwrap();

        let config = DaemonConfig::load(&path).unwrap();

        assert_eq!(config.sampling_interval(), Duration::from_secs(1));
    }

    #[test]
    fn rejects_oversized_configuration() {
        let contents = " ".repeat(MAX_CONFIG_BYTES + 1);

        assert!(matches!(
            DaemonConfig::parse_toml(&contents),
            Err(ConfigError::FileTooLarge)
        ));

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("large.toml");

        std::fs::write(&path, contents).unwrap();

        assert!(matches!(
            DaemonConfig::load(&path),
            Err(ConfigError::FileTooLarge)
        ));
    }
}
