use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanTarget {
    pub channel: u32,
    pub rpm: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoolingRequest {
    Automatic,
    Maximum,
    Manual(Vec<FanTarget>),
}

#[derive(Debug, Clone, Copy)]
pub struct FanLimits {
    pub channel: u32,
    pub minimum_rpm: u32,
    pub maximum_rpm: u32,
    pub step_rpm: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ControlError {
    InvalidLimits,
    UnknownChannel(u32),
    DuplicateChannel(u32),
    MissingChannel(u32),

    OutOfRange { channel: u32, rpm: u32 },

    MisalignedTarget { channel: u32, rpm: u32 },

    BackendFailure(String),
}

pub trait CoolingController {
    fn submit(&mut self, request: CoolingRequest) -> Result<(), ControlError>;
}

#[derive(Debug)]
pub struct ControlValidator {
    limits: HashMap<u32, FanLimits>,
}

impl ControlValidator {
    pub fn new(limits: Vec<FanLimits>) -> Result<Self, ControlError> {
        if limits.is_empty() {
            return Err(ControlError::InvalidLimits);
        }

        let mut map = HashMap::new();

        for limit in limits {
            if limit.step_rpm == 0 || limit.minimum_rpm > limit.maximum_rpm {
                return Err(ControlError::InvalidLimits);
            }

            if map.insert(limit.channel, limit).is_some() {
                return Err(ControlError::InvalidLimits);
            }
        }

        Ok(Self { limits: map })
    }

    pub fn validate(&self, request: &CoolingRequest) -> Result<(), ControlError> {
        match request {
            CoolingRequest::Automatic | CoolingRequest::Maximum => Ok(()),

            CoolingRequest::Manual(targets) => self.validate_manual(targets),
        }
    }

    fn validate_manual(&self, targets: &[FanTarget]) -> Result<(), ControlError> {
        let mut seen = HashSet::new();

        for target in targets {
            if !seen.insert(target.channel) {
                return Err(ControlError::DuplicateChannel(target.channel));
            }

            let Some(limits) = self.limits.get(&target.channel) else {
                return Err(ControlError::UnknownChannel(target.channel));
            };

            if target.rpm < limits.minimum_rpm || target.rpm > limits.maximum_rpm {
                return Err(ControlError::OutOfRange {
                    channel: target.channel,
                    rpm: target.rpm,
                });
            }

            if (target.rpm - limits.minimum_rpm) % limits.step_rpm != 0 {
                return Err(ControlError::MisalignedTarget {
                    channel: target.channel,
                    rpm: target.rpm,
                });
            }
        }

        for channel in self.limits.keys() {
            if !seen.contains(channel) {
                return Err(ControlError::MissingChannel(*channel));
            }
        }

        Ok(())
    }
}

#[derive(Debug)]
pub struct SimulatedController {
    validator: ControlValidator,
    state: CoolingRequest,
}

impl SimulatedController {
    pub fn new(limits: Vec<FanLimits>) -> Result<Self, ControlError> {
        Ok(Self {
            validator: ControlValidator::new(limits)?,
            state: CoolingRequest::Automatic,
        })
    }

    pub fn requested_state(&self) -> &CoolingRequest {
        &self.state
    }
}

impl CoolingController for SimulatedController {
    fn submit(&mut self, request: CoolingRequest) -> Result<(), ControlError> {
        self.validator.validate(&request)?;

        self.state = request;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controller() -> SimulatedController {
        SimulatedController::new(vec![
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
        .unwrap()
    }

    fn manual(first: u32, second: u32) -> CoolingRequest {
        CoolingRequest::Manual(vec![
            FanTarget {
                channel: 1,
                rpm: first,
            },
            FanTarget {
                channel: 2,
                rpm: second,
            },
        ])
    }

    #[test]
    fn starts_in_automatic_mode() {
        let controller = controller();

        assert_eq!(controller.requested_state(), &CoolingRequest::Automatic);
    }

    #[test]
    fn accepts_valid_manual_request() {
        let mut controller = controller();

        let request = manual(2800, 2500);

        assert_eq!(controller.submit(request.clone()), Ok(()));

        assert_eq!(controller.requested_state(), &request);
    }

    #[test]
    fn rejects_out_of_range_targets() {
        let mut controller = controller();

        assert_eq!(
            controller.submit(manual(5000, 2500)),
            Err(ControlError::OutOfRange {
                channel: 1,
                rpm: 5000,
            })
        );

        assert_eq!(
            controller.submit(manual(2800, 0)),
            Err(ControlError::OutOfRange { channel: 2, rpm: 0 })
        );
    }

    #[test]
    fn rejects_misaligned_rpm() {
        let mut controller = controller();

        assert_eq!(
            controller.submit(manual(2850, 2500)),
            Err(ControlError::MisalignedTarget {
                channel: 1,
                rpm: 2850,
            })
        );
    }

    #[test]
    fn rejects_missing_and_unknown_channels() {
        let mut controller = controller();

        let missing = CoolingRequest::Manual(vec![FanTarget {
            channel: 1,
            rpm: 2800,
        }]);

        assert_eq!(
            controller.submit(missing),
            Err(ControlError::MissingChannel(2))
        );

        let unknown = CoolingRequest::Manual(vec![FanTarget {
            channel: 3,
            rpm: 2800,
        }]);

        assert_eq!(
            controller.submit(unknown),
            Err(ControlError::UnknownChannel(3))
        );
    }

    #[test]
    fn rejects_duplicate_channels() {
        let mut controller = controller();

        let request = CoolingRequest::Manual(vec![
            FanTarget {
                channel: 1,
                rpm: 2800,
            },
            FanTarget {
                channel: 1,
                rpm: 2900,
            },
        ]);

        assert_eq!(
            controller.submit(request),
            Err(ControlError::DuplicateChannel(1))
        );
    }

    #[test]
    fn invalid_request_does_not_change_state() {
        let mut controller = controller();

        let valid = manual(2800, 2500);

        controller.submit(valid.clone()).unwrap();

        assert!(controller.submit(manual(5000, 0)).is_err());

        assert_eq!(controller.requested_state(), &valid);
    }

    #[test]
    fn supports_simulated_mode_transitions() {
        let mut controller = controller();

        controller.submit(manual(2800, 2500)).unwrap();

        controller.submit(CoolingRequest::Maximum).unwrap();

        assert_eq!(controller.requested_state(), &CoolingRequest::Maximum);

        controller.submit(CoolingRequest::Automatic).unwrap();

        assert_eq!(controller.requested_state(), &CoolingRequest::Automatic);
    }

    #[test]
    fn rejects_invalid_limits() {
        let result = SimulatedController::new(vec![FanLimits {
            channel: 1,
            minimum_rpm: 1000,
            maximum_rpm: 4300,
            step_rpm: 0,
        }]);

        assert!(matches!(result, Err(ControlError::InvalidLimits)));
    }
}
