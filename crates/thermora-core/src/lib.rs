pub mod control;
pub mod control_engine;
pub mod cooling_profile;
pub mod diagnostics;
pub mod engine;
pub mod fan_curve;
pub mod history;
pub mod hysteresis;
pub mod metric_history;
pub mod models;
pub mod monitor;
pub mod rate_limiter;
pub mod recovery;
pub mod telemetry;
pub mod temperature_policy;
pub mod thermal_safety;

pub use control::{
    ControlError, ControlValidator, CoolingController, CoolingRequest, FanLimits, FanTarget,
    SimulatedController,
};

pub use control_engine::{
    SessionBuildError, SessionConfig, SessionOutcome, SessionStopReason, SimulatedControlSession,
};

pub use cooling_profile::{
    CoolingPreset, CoolingProfile, CoolingProfileKind, ManagedCoolingProfile, ProfileError,
    TransitionSettings,
};

pub use diagnostics::{
    FanActivity, FanObservation, FanPairObservation, observe_fan, observe_fan_pair,
};

pub use engine::{SamplingConfig, SamplingStats, TelemetryEngine, TelemetryProvider};

pub use fan_curve::{CurveError, CurvePoint, FanCurve};

pub use history::History;

pub use hysteresis::{Hysteresis, HysteresisDecision, HysteresisError, HysteresisReason};

pub use metric_history::{
    IngestReport, MetricHistoryStore, MetricPoint, MetricSummary, MetricTimeline, PointValue,
};

pub use models::{CoolingMode, Fan, HardwareSnapshot, SensorValue};

pub use monitor::HardwareMonitor;

pub use rate_limiter::{RateLimitDecision, RateLimitError, RateLimitReason, RateLimiter};

pub use recovery::{
    RecoveryAction, RecoveryEvent, RecoveryMachine, RecoveryState, TransitionError,
};

pub use temperature_policy::{
    CoolingDecision, SensorDemand, TemperaturePolicy, TemperaturePolicyError, TemperatureRule,
};

pub use telemetry::{
    BackendStatus, MetricId, MetricKind, MetricReading, TelemetryFrame, TelemetrySource,
};

pub use thermal_safety::{
    SafetyConfigError, SafetyFault, SafetyOutcome, SensorThermalLimits, ThermalSafetyPolicy,
};
