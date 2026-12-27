use std::ops::ControlFlow;
use std::thread;
use std::time::{Duration, Instant};

use crate::TelemetryFrame;

pub trait TelemetryProvider {
    fn collect(&mut self) -> TelemetryFrame;
}

#[derive(Debug, Clone, Copy)]
pub struct SamplingConfig {
    interval: Duration,
    max_samples: usize,
}

impl SamplingConfig {
    pub fn new(interval: Duration, max_samples: usize) -> Option<Self> {
        if interval.is_zero() || max_samples == 0 {
            return None;
        }

        Some(Self {
            interval,
            max_samples,
        })
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SamplingStats {
    pub samples: usize,
    pub overruns: usize,
    pub stopped_early: bool,
}

pub struct TelemetryEngine<P> {
    provider: P,
    config: SamplingConfig,
}

impl<P: TelemetryProvider> TelemetryEngine<P> {
    pub fn new(provider: P, config: SamplingConfig) -> Self {
        Self { provider, config }
    }

    pub fn run(
        &mut self,
        on_frame: impl FnMut(usize, TelemetryFrame) -> ControlFlow<()>,
    ) -> SamplingStats {
        self.run_with_sleep(on_frame, thread::sleep)
    }

    fn run_with_sleep(
        &mut self,
        mut on_frame: impl FnMut(usize, TelemetryFrame) -> ControlFlow<()>,
        mut sleep: impl FnMut(Duration),
    ) -> SamplingStats {
        let mut stats = SamplingStats::default();

        for number in 1..=self.config.max_samples {
            let started = Instant::now();

            let frame = self.provider.collect();

            stats.samples += 1;

            let decision = on_frame(number, frame);

            let (delay, overrun) = cycle_pacing(self.config.interval, started.elapsed());

            if overrun {
                stats.overruns += 1;
            }

            if decision.is_break() {
                stats.stopped_early = number < self.config.max_samples;

                break;
            }

            if number == self.config.max_samples {
                break;
            }

            if !delay.is_zero() {
                sleep(delay);
            }
        }

        stats
    }
}

fn cycle_pacing(interval: Duration, elapsed: Duration) -> (Duration, bool) {
    (interval.saturating_sub(elapsed), elapsed > interval)
}
#[cfg(test)]
mod tests {
    use super::*;

    use std::time::SystemTime;

    use crate::BackendStatus;

    #[derive(Default)]
    struct MockProvider {
        calls: usize,
        fail_first: bool,
    }

    impl TelemetryProvider for MockProvider {
        fn collect(&mut self) -> TelemetryFrame {
            self.calls += 1;

            let hwmon_status = if self.fail_first && self.calls == 1 {
                BackendStatus::Failed("Mock failure".to_string())
            } else {
                BackendStatus::Ready
            };

            TelemetryFrame {
                sampled_at: SystemTime::now(),
                collection_duration: Duration::ZERO,
                hwmon_status,
                nvidia_status: BackendStatus::Disabled,
                metrics: Vec::new(),
                warnings: Vec::new(),
            }
        }
    }

    #[test]
    fn rejects_invalid_configuration() {
        assert!(SamplingConfig::new(Duration::ZERO, 10).is_none());

        assert!(SamplingConfig::new(Duration::from_secs(2), 0).is_none());
    }

    #[test]
    fn collects_configured_number_of_samples() {
        let config = SamplingConfig::new(Duration::from_secs(60), 3).unwrap();

        let provider = MockProvider::default();

        let mut engine = TelemetryEngine::new(provider, config);

        let mut numbers = Vec::new();
        let mut waits = 0;

        let stats = engine.run_with_sleep(
            |number, _| {
                numbers.push(number);
                ControlFlow::Continue(())
            },
            |_| {
                waits += 1;
            },
        );

        assert_eq!(numbers, vec![1, 2, 3]);
        assert_eq!(stats.samples, 3);
        assert_eq!(waits, 2);
        assert!(!stats.stopped_early);
    }

    #[test]
    fn supports_early_stop() {
        let config = SamplingConfig::new(Duration::from_secs(60), 10).unwrap();

        let provider = MockProvider::default();

        let mut engine = TelemetryEngine::new(provider, config);

        let stats = engine.run_with_sleep(
            |number, _| {
                if number == 2 {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            },
            |_| {},
        );

        assert_eq!(stats.samples, 2);
        assert!(stats.stopped_early);
    }

    #[test]
    fn handles_sampling_overrun() {
        let interval = Duration::from_secs(2);

        let (delay, overrun) = cycle_pacing(interval, Duration::from_millis(500));

        assert_eq!(delay, Duration::from_millis(1500));

        assert!(!overrun);

        let (delay, overrun) = cycle_pacing(interval, Duration::from_secs(3));

        assert_eq!(delay, Duration::ZERO);
        assert!(overrun);
    }

    #[test]
    fn continues_after_backend_failure() {
        let config = SamplingConfig::new(Duration::from_secs(60), 2).unwrap();

        let provider = MockProvider {
            calls: 0,
            fail_first: true,
        };

        let mut engine = TelemetryEngine::new(provider, config);

        let mut statuses = Vec::new();

        let stats = engine.run_with_sleep(
            |_, frame| {
                statuses.push(frame.hwmon_status);
                ControlFlow::Continue(())
            },
            |_| {},
        );

        assert_eq!(stats.samples, 2);

        assert!(matches!(&statuses[0], BackendStatus::Failed(_)));

        assert_eq!(statuses[1], BackendStatus::Ready);
    }
}
