use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HysteresisError {
    InvalidDecreaseThreshold,
    InvalidDemand,
    NonIncreasingTimestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HysteresisReason {
    Initial,
    ImmediateIncrease,
    Unchanged,
    WithinDeadband,
    WaitingForDecrease,
    DecreaseAccepted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HysteresisDecision {
    pub requested_percent: u8,
    pub stabilized_percent: u8,
    pub reason: HysteresisReason,
}

#[derive(Debug, Clone)]
pub struct Hysteresis {
    decrease_threshold: u8,
    decrease_hold: Duration,
    output: Option<u8>,
    pending_since: Option<Duration>,
    last_observation: Option<Duration>,
}
impl Hysteresis {
    pub fn new(decrease_threshold: u8, decrease_hold: Duration) -> Result<Self, HysteresisError> {
        if decrease_threshold == 0 || decrease_threshold > 100 {
            return Err(HysteresisError::InvalidDecreaseThreshold);
        }

        Ok(Self {
            decrease_threshold,
            decrease_hold,
            output: None,
            pending_since: None,
            last_observation: None,
        })
    }

    pub fn current_output(&self) -> Option<u8> {
        self.output
    }

    pub fn reset(&mut self) {
        self.output = None;
        self.pending_since = None;
        self.last_observation = None;
    }
}

impl Hysteresis {
    pub fn update(
        &mut self,
        requested_percent: u8,
        observed_at: Duration,
    ) -> Result<HysteresisDecision, HysteresisError> {
        if requested_percent > 100 {
            return Err(HysteresisError::InvalidDemand);
        }

        if self
            .last_observation
            .is_some_and(|last| observed_at <= last)
        {
            return Err(HysteresisError::NonIncreasingTimestamp);
        }

        self.last_observation = Some(observed_at);

        let (stabilized_percent, reason) = match self.output {
            None => {
                self.pending_since = None;

                (requested_percent, HysteresisReason::Initial)
            }

            Some(current) if requested_percent > current => {
                self.pending_since = None;

                (requested_percent, HysteresisReason::ImmediateIncrease)
            }

            Some(current) if requested_percent == current => {
                self.pending_since = None;

                (current, HysteresisReason::Unchanged)
            }

            Some(current) => {
                let decrease = current - requested_percent;

                if decrease < self.decrease_threshold {
                    self.pending_since = None;

                    (current, HysteresisReason::WithinDeadband)
                } else {
                    let pending_since = *self.pending_since.get_or_insert(observed_at);

                    let elapsed = observed_at - pending_since;

                    if elapsed >= self.decrease_hold {
                        self.pending_since = None;

                        (requested_percent, HysteresisReason::DecreaseAccepted)
                    } else {
                        (current, HysteresisReason::WaitingForDecrease)
                    }
                }
            }
        };

        self.output = Some(stabilized_percent);

        Ok(HysteresisDecision {
            requested_percent,
            stabilized_percent,
            reason,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> Hysteresis {
        Hysteresis::new(5, Duration::from_secs(3)).unwrap()
    }

    fn sample(hysteresis: &mut Hysteresis, seconds: u64, demand: u8) -> HysteresisDecision {
        hysteresis
            .update(demand, Duration::from_secs(seconds))
            .unwrap()
    }

    #[test]
    fn rejects_invalid_threshold() {
        for threshold in [0, 101] {
            assert_eq!(
                Hysteresis::new(threshold, Duration::from_secs(3),).unwrap_err(),
                HysteresisError::InvalidDecreaseThreshold
            );
        }
    }

    #[test]
    fn accepts_first_observation() {
        let mut hysteresis = engine();

        assert_eq!(hysteresis.current_output(), None);

        let decision = sample(&mut hysteresis, 0, 55);

        assert_eq!(decision.stabilized_percent, 55);
        assert_eq!(decision.reason, HysteresisReason::Initial);
    }

    #[test]
    fn accepts_increases_immediately() {
        let mut hysteresis = engine();

        sample(&mut hysteresis, 0, 55);

        let decision = sample(&mut hysteresis, 1, 80);

        assert_eq!(decision.stabilized_percent, 80);
        assert_eq!(decision.reason, HysteresisReason::ImmediateIncrease);
    }

    #[test]
    fn ignores_decreases_within_deadband() {
        let mut hysteresis = engine();

        sample(&mut hysteresis, 0, 60);

        let decision = sample(&mut hysteresis, 1, 57);

        assert_eq!(decision.stabilized_percent, 60);
        assert_eq!(decision.reason, HysteresisReason::WithinDeadband);
    }

    #[test]
    fn waits_before_decreasing() {
        let mut hysteresis = engine();

        sample(&mut hysteresis, 0, 60);

        let first = sample(&mut hysteresis, 1, 50);
        let second = sample(&mut hysteresis, 2, 48);

        assert_eq!(first.stabilized_percent, 60);
        assert_eq!(second.stabilized_percent, 60);

        assert_eq!(second.reason, HysteresisReason::WaitingForDecrease);
    }

    #[test]
    fn accepts_decrease_after_hold_duration() {
        let mut hysteresis = engine();

        sample(&mut hysteresis, 0, 60);
        sample(&mut hysteresis, 1, 55);
        sample(&mut hysteresis, 2, 55);
        sample(&mut hysteresis, 3, 55);

        let decision = sample(&mut hysteresis, 4, 55);

        assert_eq!(decision.stabilized_percent, 55);
        assert_eq!(decision.reason, HysteresisReason::DecreaseAccepted);
    }

    #[test]
    fn cancels_decrease_when_within_deadband() {
        let mut hysteresis = engine();

        sample(&mut hysteresis, 0, 60);
        sample(&mut hysteresis, 1, 50);
        sample(&mut hysteresis, 2, 58);

        let decision = sample(&mut hysteresis, 4, 50);

        assert_eq!(decision.stabilized_percent, 60);
        assert_eq!(decision.reason, HysteresisReason::WaitingForDecrease);
    }

    #[test]
    fn cancels_decrease_when_demand_increases() {
        let mut hysteresis = engine();

        sample(&mut hysteresis, 0, 60);
        sample(&mut hysteresis, 1, 50);
        sample(&mut hysteresis, 2, 70);

        let decision = sample(&mut hysteresis, 4, 50);

        assert_eq!(decision.stabilized_percent, 70);
        assert_eq!(decision.reason, HysteresisReason::WaitingForDecrease);
    }

    #[test]
    fn supports_zero_hold_duration() {
        let mut hysteresis = Hysteresis::new(5, Duration::ZERO).unwrap();

        sample(&mut hysteresis, 0, 60);

        let decision = sample(&mut hysteresis, 1, 50);

        assert_eq!(decision.stabilized_percent, 50);
        assert_eq!(decision.reason, HysteresisReason::DecreaseAccepted);
    }

    #[test]
    fn rejects_invalid_demand_without_state_change() {
        let mut hysteresis = engine();

        sample(&mut hysteresis, 0, 60);

        assert_eq!(
            hysteresis.update(101, Duration::from_secs(1),),
            Err(HysteresisError::InvalidDemand)
        );

        assert_eq!(hysteresis.current_output(), Some(60));

        let decision = sample(&mut hysteresis, 1, 70);

        assert_eq!(decision.stabilized_percent, 70);
    }

    #[test]
    fn rejects_non_increasing_timestamps() {
        let mut hysteresis = engine();

        sample(&mut hysteresis, 5, 60);

        for seconds in [4, 5] {
            assert_eq!(
                hysteresis.update(80, Duration::from_secs(seconds),),
                Err(HysteresisError::NonIncreasingTimestamp)
            );
        }

        assert_eq!(hysteresis.current_output(), Some(60));
    }

    #[test]
    fn resets_internal_state() {
        let mut hysteresis = engine();

        sample(&mut hysteresis, 5, 60);
        sample(&mut hysteresis, 6, 50);

        hysteresis.reset();

        assert_eq!(hysteresis.current_output(), None);

        let decision = sample(&mut hysteresis, 0, 40);

        assert_eq!(decision.stabilized_percent, 40);
        assert_eq!(decision.reason, HysteresisReason::Initial);
    }
}
