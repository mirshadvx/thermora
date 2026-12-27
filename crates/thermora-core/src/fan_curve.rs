#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurvePoint {
    pub temperature_mc: i32,
    pub demand_percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CurveError {
    InsufficientPoints,
    DemandOutOfRange,
    TemperatureNotIncreasing,
    DemandNotMonotonic,
}

#[derive(Debug, Clone)]
pub struct FanCurve {
    points: Vec<CurvePoint>,
}

impl FanCurve {
    pub fn new(points: Vec<CurvePoint>) -> Result<Self, CurveError> {
        if points.len() < 2 {
            return Err(CurveError::InsufficientPoints);
        }

        for point in &points {
            if point.demand_percent > 100 {
                return Err(CurveError::DemandOutOfRange);
            }
        }

        for pair in points.windows(2) {
            let first = pair[0];
            let second = pair[1];

            if second.temperature_mc <= first.temperature_mc {
                return Err(CurveError::TemperatureNotIncreasing);
            }

            if second.demand_percent < first.demand_percent {
                return Err(CurveError::DemandNotMonotonic);
            }
        }

        Ok(Self { points })
    }

    pub fn points(&self) -> &[CurvePoint] {
        &self.points
    }

    pub fn evaluate(&self, temperature_mc: i32) -> u8 {
        let first = self.points[0];
        let last = self.points[self.points.len() - 1];

        if temperature_mc <= first.temperature_mc {
            return first.demand_percent;
        }

        if temperature_mc >= last.temperature_mc {
            return last.demand_percent;
        }

        for pair in self.points.windows(2) {
            let lower = pair[0];
            let upper = pair[1];

            if temperature_mc <= upper.temperature_mc {
                return Self::interpolate(lower, upper, temperature_mc);
            }
        }

        last.demand_percent
    }

    fn interpolate(lower: CurvePoint, upper: CurvePoint, temperature_mc: i32) -> u8 {
        let elapsed = i64::from(temperature_mc) - i64::from(lower.temperature_mc);

        let span = i64::from(upper.temperature_mc) - i64::from(lower.temperature_mc);

        let demand_span = i64::from(upper.demand_percent) - i64::from(lower.demand_percent);

        let increase = (elapsed * demand_span + span - 1) / span;

        (i64::from(lower.demand_percent) + increase) as u8
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn point(temperature_mc: i32, demand_percent: u8) -> CurvePoint {
        CurvePoint {
            temperature_mc,
            demand_percent,
        }
    }

    fn example_curve() -> FanCurve {
        FanCurve::new(vec![
            point(30_000, 25),
            point(40_000, 30),
            point(60_000, 55),
            point(80_000, 100),
        ])
        .unwrap()
    }

    #[test]
    fn accepts_valid_curve() {
        assert_eq!(example_curve().points().len(), 4);
    }

    #[test]
    fn rejects_insufficient_points() {
        assert_eq!(
            FanCurve::new(vec![point(30_000, 25)]).unwrap_err(),
            CurveError::InsufficientPoints
        );
    }

    #[test]
    fn rejects_invalid_demand() {
        assert_eq!(
            FanCurve::new(vec![point(30_000, 25), point(60_000, 101),]).unwrap_err(),
            CurveError::DemandOutOfRange
        );
    }

    #[test]
    fn rejects_duplicate_temperatures() {
        assert_eq!(
            FanCurve::new(vec![point(40_000, 25), point(40_000, 50),]).unwrap_err(),
            CurveError::TemperatureNotIncreasing
        );
    }

    #[test]
    fn rejects_unordered_temperatures() {
        assert_eq!(
            FanCurve::new(vec![point(60_000, 25), point(40_000, 50),]).unwrap_err(),
            CurveError::TemperatureNotIncreasing
        );
    }

    #[test]
    fn rejects_decreasing_demand() {
        assert_eq!(
            FanCurve::new(vec![point(40_000, 70), point(60_000, 30),]).unwrap_err(),
            CurveError::DemandNotMonotonic
        );
    }

    #[test]
    fn clamps_below_first_point() {
        assert_eq!(example_curve().evaluate(20_000), 25);
    }

    #[test]
    fn clamps_above_last_point() {
        assert_eq!(example_curve().evaluate(90_000), 100);
    }

    #[test]
    fn evaluates_exact_curve_points() {
        let curve = example_curve();

        assert_eq!(curve.evaluate(40_000), 30);
        assert_eq!(curve.evaluate(60_000), 55);
        assert_eq!(curve.evaluate(80_000), 100);
    }

    #[test]
    fn interpolates_between_points() {
        assert_eq!(example_curve().evaluate(70_000), 78);
    }

    #[test]
    fn rounds_interpolation_upward() {
        assert_eq!(example_curve().evaluate(50_000), 43);
    }

    #[test]
    fn supports_flat_curve_segments() {
        let curve = FanCurve::new(vec![point(30_000, 50), point(60_000, 50)]).unwrap();

        assert_eq!(curve.evaluate(45_000), 50);
    }
}
