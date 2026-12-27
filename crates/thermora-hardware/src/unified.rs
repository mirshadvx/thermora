use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use crate::nvidia::{NvidiaDeviceSample, NvidiaMonitor};
use crate::sampling::{SamplingFrame, collect_frame};

pub enum BackendSample<T> {
    Disabled,
    Ready(T),
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NvidiaPolicy {
    Disabled,
    Explicit,
}

pub struct UnifiedFrame {
    pub sampled_at: SystemTime,
    pub collection_duration: Duration,
    pub hwmon: BackendSample<SamplingFrame>,
    pub nvidia: BackendSample<Vec<NvidiaDeviceSample>>,
}

enum NvidiaBackend {
    Disabled,
    Available(Box<NvidiaMonitor>),
    Unavailable(String),
}

pub struct UnifiedMonitor {
    hwmon_root: PathBuf,
    nvidia: NvidiaBackend,
}

impl UnifiedMonitor {
    pub fn new(hwmon_root: PathBuf, policy: NvidiaPolicy) -> Self {
        let nvidia = match policy {
            NvidiaPolicy::Disabled => NvidiaBackend::Disabled,

            NvidiaPolicy::Explicit => match NvidiaMonitor::new() {
                Ok(monitor) => NvidiaBackend::Available(Box::new(monitor)),
                Err(err) => NvidiaBackend::Unavailable(err.to_string()),
            },
        };

        Self { hwmon_root, nvidia }
    }

    pub fn sample(&self) -> UnifiedFrame {
        let sampled_at = SystemTime::now();
        let started = Instant::now();

        let hwmon = match collect_frame(&self.hwmon_root) {
            Ok(frame) => BackendSample::Ready(frame),
            Err(err) => BackendSample::Failed(err.to_string()),
        };

        let nvidia = match &self.nvidia {
            NvidiaBackend::Disabled => BackendSample::Disabled,

            NvidiaBackend::Unavailable(reason) => BackendSample::Failed(reason.clone()),

            NvidiaBackend::Available(monitor) => match monitor.sample() {
                Ok(devices) => BackendSample::Ready(devices),
                Err(err) => BackendSample::Failed(err.to_string()),
            },
        };

        UnifiedFrame {
            sampled_at,
            collection_duration: started.elapsed(),
            hwmon,
            nvidia,
        }
    }
}
impl thermora_core::TelemetryProvider for UnifiedMonitor {
    fn collect(&mut self) -> thermora_core::TelemetryFrame {
        let frame = self.sample();

        crate::normalization::normalize(&frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn disables_nvidia_by_policy() {
        let root = tempdir().unwrap();

        let monitor = UnifiedMonitor::new(root.path().to_path_buf(), NvidiaPolicy::Disabled);

        let frame = monitor.sample();

        assert!(matches!(frame.nvidia, BackendSample::Disabled));
    }

    #[test]
    fn collects_hwmon_when_nvidia_disabled() {
        let root = tempdir().unwrap();

        let monitor = UnifiedMonitor::new(root.path().to_path_buf(), NvidiaPolicy::Disabled);

        let frame = monitor.sample();

        assert!(matches!(frame.hwmon, BackendSample::Ready(_)));
    }

    #[test]
    fn handles_hwmon_failure() {
        let root = tempdir().unwrap();

        let monitor = UnifiedMonitor::new(root.path().join("missing"), NvidiaPolicy::Disabled);

        let frame = monitor.sample();

        assert!(matches!(frame.hwmon, BackendSample::Failed(_)));

        assert!(matches!(frame.nvidia, BackendSample::Disabled));
    }

    #[test]
    fn isolates_nvidia_initialization_failure() {
        let root = tempdir().unwrap();

        let monitor = UnifiedMonitor {
            hwmon_root: root.path().to_path_buf(),
            nvidia: NvidiaBackend::Unavailable("Mock NVML failure".to_string()),
        };

        let frame = monitor.sample();

        assert!(matches!(frame.hwmon, BackendSample::Ready(_)));

        assert!(matches!(frame.nvidia, BackendSample::Failed(_)));
    }
}
