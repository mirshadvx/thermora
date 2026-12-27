use std::time::Duration;

const UNITS_PER_PERCENT: u128 = 1_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateLimitError {
    InvalidDecreaseRate,
    InvalidObservationGap,
    InvalidDemand,
    NonIncreasingTimestamp,
    ObservationGapExceeded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateLimitReason {
    Initial,
    ImmediateIncrease,
    Unchanged,
    RateLimitedDecrease,
    TargetReached,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitDecision {
    pub requested_percent: u8,
    pub output_percent: u8,
    pub reason: RateLimitReason,
}

#[derive(Debug, Clone)]
pub struct RateLimiter {
    decrease_rate: u8,
    max_observation_gap: Duration,
    output_units: Option<u128>,
    last_observation: Option<Duration>,
}

impl RateLimiter {
    pub fn new(decrease_rate: u8, max_observation_gap: Duration) -> Result<Self, RateLimitError> {
        if decrease_rate == 0 || decrease_rate > 100 {
            return Err(RateLimitError::InvalidDecreaseRate);
        }

        if max_observation_gap.is_zero() {
            return Err(RateLimitError::InvalidObservationGap);
        }

        Ok(Self {
            decrease_rate,
            max_observation_gap,
            output_units: None,
            last_observation: None,
        })
    }

    pub fn current_output(&self) -> Option<u8> {
        self.output_units.map(Self::to_percent)
    }

    pub fn reset(&mut self) {
        self.output_units = None;
        self.last_observation = None;
    }

    fn to_percent(units: u128) -> u8 {
        units.div_ceil(UNITS_PER_PERCENT) as u8
    }
}

impl RateLimiter {
    pub fn update(
        &mut self,
        requested_percent: u8,
        observed_at: Duration,
    ) -> Result<RateLimitDecision, RateLimitError> {
        if requested_percent > 100 {
            return Err(RateLimitError::InvalidDemand);
        }

        let elapsed = match self.last_observation {
            Some(last) => {
                if observed_at <= last {
                    return Err(RateLimitError::NonIncreasingTimestamp);
                }

                let elapsed = observed_at - last;

                if elapsed > self.max_observation_gap {
                    return Err(RateLimitError::ObservationGapExceeded);
                }

                elapsed
            }

            None => Duration::ZERO,
        };

        let target_units = u128::from(requested_percent) * UNITS_PER_PERCENT;

        let (output_units, reason) = match self.output_units {
            None => (target_units, RateLimitReason::Initial),

            Some(current) if target_units > current => {
                (target_units, RateLimitReason::ImmediateIncrease)
            }

            Some(current) if target_units == current => (current, RateLimitReason::Unchanged),

            Some(current) => {
                let allowed_decrease = u128::from(self.decrease_rate) * elapsed.as_nanos();

                let required_decrease = current - target_units;

                let actual_decrease = allowed_decrease.min(required_decrease);

                let next_output = current - actual_decrease;

                let reason = if next_output == target_units {
                    RateLimitReason::TargetReached
                } else {
                    RateLimitReason::RateLimitedDecrease
                };

                (next_output, reason)
            }
        };

        self.output_units = Some(output_units);
        self.last_observation = Some(observed_at);

        Ok(RateLimitDecision {
            requested_percent,
            output_percent: Self::to_percent(output_units),
            reason,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limiter() -> RateLimiter {
        RateLimiter::new(2, Duration::from_secs(3)).unwrap()
    }

    fn sample(limiter: &mut RateLimiter, milliseconds: u64, demand: u8) -> RateLimitDecision {
        limiter
            .update(demand, Duration::from_millis(milliseconds))
            .unwrap()
    }

    #[test]
    fn rejects_invalid_configuration() {
        for rate in [0, 101] {
            assert_eq!(
                RateLimiter::new(rate, Duration::from_secs(3),).unwrap_err(),
                RateLimitError::InvalidDecreaseRate
            );
        }

        assert_eq!(
            RateLimiter::new(2, Duration::ZERO).unwrap_err(),
            RateLimitError::InvalidObservationGap
        );
    }

    #[test]
    fn accepts_initial_demand() {
        let mut limiter = limiter();

        assert_eq!(limiter.current_output(), None);

        let decision = sample(&mut limiter, 0, 60);

        assert_eq!(decision.output_percent, 60);
        assert_eq!(decision.reason, RateLimitReason::Initial);
    }

    #[test]
    fn allows_immediate_increases() {
        let mut limiter = limiter();

        sample(&mut limiter, 0, 40);

        let decision = sample(&mut limiter, 1000, 90);

        assert_eq!(decision.output_percent, 90);
        assert_eq!(decision.reason, RateLimitReason::ImmediateIncrease);
    }

    #[test]
    fn limits_decrease_by_elapsed_time() {
        let mut limiter = limiter();

        sample(&mut limiter, 0, 80);

        let decision = sample(&mut limiter, 2000, 40);

        assert_eq!(decision.output_percent, 76);
        assert_eq!(decision.reason, RateLimitReason::RateLimitedDecrease);
    }

    #[test]
    fn reaches_target_without_overshooting() {
        let mut limiter = limiter();

        sample(&mut limiter, 0, 60);

        let decision = sample(&mut limiter, 2000, 59);

        assert_eq!(decision.output_percent, 59);
        assert_eq!(decision.reason, RateLimitReason::TargetReached);
    }

    #[test]
    fn preserves_fractional_progress() {
        let mut limiter = RateLimiter::new(1, Duration::from_secs(3)).unwrap();

        sample(&mut limiter, 0, 60);

        for milliseconds in [250, 500, 750] {
            let decision = sample(&mut limiter, milliseconds, 40);

            assert_eq!(decision.output_percent, 60);
        }

        let decision = sample(&mut limiter, 1000, 40);

        assert_eq!(decision.output_percent, 59);
    }

    #[test]
    fn does_not_accumulate_unused_time() {
        let mut limiter = limiter();

        sample(&mut limiter, 0, 60);
        sample(&mut limiter, 2000, 60);

        let decision = sample(&mut limiter, 3000, 40);

        assert_eq!(decision.output_percent, 58);
    }

    #[test]
    fn does_not_accumulate_unused_decrease_capacity() {
        let mut limiter = limiter();

        sample(&mut limiter, 0, 60);
        sample(&mut limiter, 1000, 59);

        let decision = sample(&mut limiter, 2000, 40);

        assert_eq!(decision.output_percent, 57);
    }

    #[test]
    fn rejects_invalid_demand_without_state_change() {
        let mut limiter = limiter();

        sample(&mut limiter, 0, 60);

        assert_eq!(
            limiter.update(101, Duration::from_secs(1),),
            Err(RateLimitError::InvalidDemand)
        );

        assert_eq!(limiter.current_output(), Some(60));

        let decision = sample(&mut limiter, 1000, 40);

        assert_eq!(decision.output_percent, 58);
    }

    #[test]
    fn rejects_non_increasing_timestamps() {
        let mut limiter = limiter();

        sample(&mut limiter, 1000, 60);

        for milliseconds in [500, 1000] {
            assert_eq!(
                limiter.update(40, Duration::from_millis(milliseconds),),
                Err(RateLimitError::NonIncreasingTimestamp)
            );
        }

        assert_eq!(limiter.current_output(), Some(60));
    }

    #[test]
    fn rejects_excessive_observation_gap() {
        let mut limiter = limiter();

        sample(&mut limiter, 0, 80);

        assert_eq!(
            limiter.update(40, Duration::from_secs(10),),
            Err(RateLimitError::ObservationGapExceeded)
        );

        assert_eq!(limiter.current_output(), Some(80));
    }

    #[test]
    fn resets_internal_state() {
        let mut limiter = limiter();

        sample(&mut limiter, 5000, 80);

        limiter.reset();

        assert_eq!(limiter.current_output(), None);

        let decision = sample(&mut limiter, 0, 50);

        assert_eq!(decision.output_percent, 50);
        assert_eq!(decision.reason, RateLimitReason::Initial);
    }
}
