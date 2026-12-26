use crate::error::SeriesError;
use crate::numeric::FloatExt;
use crate::series::{DailySeries, PointZip, SeriesPoint, TimeSeries, intersect_coverage_ranges};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

/// Result of a single-date nearest-point FX exchange rate lookup (`1 unit of from` in `to`).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct ResolvedExchangeRate {
    /// Source currency/symbol.
    pub from: String,
    /// Target currency/symbol.
    pub to: String,
    /// Date originally requested by the caller.
    pub requested_date: NaiveDate,
    /// Earliest observation date across the FX leg(s) used.
    pub observed_date: NaiveDate,
    /// Exchange rate multiplier (`amount_in_from * rate = amount_in_to`).
    pub rate: f64,
}

/// Loaded daily FX series corresponding to a [`crate::registry::ConversionPath`].
pub(crate) enum FxLegs {
    Identity,
    Multiply(DailySeries),
    Divide(DailySeries),
    Cross {
        multiply: DailySeries,
        divide: DailySeries,
    },
}

/// Pure foreign-exchange conversion over sparse [`DailySeries`] and nearest-date point lookups.
pub(crate) struct FxConverter;

impl FxConverter {
    /// Converts `source` strictly by exact calendar date using `legs`:
    ///
    /// - Emits a converted observation only on dates where `source` and every required FX leg
    ///   have a present observation on that exact date.
    /// - Intersects canonical coverage spans across `source` and every required FX leg so
    ///   [`crate::series::DaySlot::Gap`] propagates over [`crate::series::DaySlot::NoTrading`].
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::InvalidFxRate`] or [`SeriesError::FxConversionOverflow`] if any FX
    /// leg has a non-positive rate or arithmetic overflows.
    pub(crate) fn convert_series(
        source: &DailySeries,
        legs: &FxLegs,
    ) -> Result<DailySeries, SeriesError> {
        if source.is_empty() {
            return Ok(DailySeries::empty());
        }
        match legs {
            FxLegs::Identity => Ok(source.clone()),
            FxLegs::Multiply(mul) => {
                let series = Self::zip_single_leg(source.series(), mul.series(), |date, p, fx| {
                    ensure_positive_rate(date, fx)?;
                    (p * fx).require_finite(|| SeriesError::FxConversionOverflow { date })
                })?;
                let coverage = intersect_coverage_ranges(source.coverage(), mul.coverage());
                Ok(DailySeries::from_series(series, coverage))
            }
            FxLegs::Divide(div) => {
                let series = Self::zip_single_leg(source.series(), div.series(), |date, p, fx| {
                    ensure_positive_rate(date, fx)?;
                    (p / fx).require_finite(|| SeriesError::FxConversionOverflow { date })
                })?;
                let coverage = intersect_coverage_ranges(source.coverage(), div.coverage());
                Ok(DailySeries::from_series(series, coverage))
            }
            FxLegs::Cross { multiply, divide } => {
                let with_mul =
                    Self::zip_single_leg(source.series(), multiply.series(), |date, p, fx| {
                        ensure_positive_rate(date, fx)?;
                        (p * fx).require_finite(|| SeriesError::FxConversionOverflow { date })
                    })?;
                let series = Self::zip_single_leg(&with_mul, divide.series(), |date, p, fx| {
                    ensure_positive_rate(date, fx)?;
                    (p / fx).require_finite(|| SeriesError::FxConversionOverflow { date })
                })?;
                let mul_cov = intersect_coverage_ranges(source.coverage(), multiply.coverage());
                let coverage = intersect_coverage_ranges(&mul_cov, divide.coverage());
                Ok(DailySeries::from_series(series, coverage))
            }
        }
    }

    /// Computes a single-date nearest-point exchange rate using `legs` on `date`.
    ///
    /// Returns `Ok(None)` if any required FX leg has no observations.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::InvalidFxRate`] or [`SeriesError::FxConversionOverflow`] if any leg
    /// has a non-positive rate or overflows.
    pub(crate) fn rate_near(
        from: &str,
        to: &str,
        date: NaiveDate,
        legs: &FxLegs,
    ) -> Result<Option<ResolvedExchangeRate>, SeriesError> {
        let (observed_date, rate) = match legs {
            FxLegs::Identity => (date, 1.0),
            FxLegs::Multiply(mul) => {
                let Some(pt) = mul.point_near(date) else {
                    return Ok(None);
                };
                ensure_positive_rate(pt.date, pt.value)?;
                (pt.date, pt.value)
            }
            FxLegs::Divide(div) => {
                let Some(pt) = div.point_near(date) else {
                    return Ok(None);
                };
                ensure_positive_rate(pt.date, pt.value)?;
                let inverted = (1.0 / pt.value)
                    .require_finite(|| SeriesError::FxConversionOverflow { date: pt.date })?;
                (pt.date, inverted)
            }
            FxLegs::Cross { multiply, divide } => {
                let (Some(m), Some(d)) = (multiply.point_near(date), divide.point_near(date))
                else {
                    return Ok(None);
                };
                ensure_positive_rate(m.date, m.value)?;
                ensure_positive_rate(d.date, d.value)?;
                let observed = m.date.min(d.date);
                let cross = (m.value / d.value)
                    .require_finite(|| SeriesError::FxConversionOverflow { date: observed })?;
                (observed, cross)
            }
        };

        Ok(Some(ResolvedExchangeRate {
            from: from.to_string(),
            to: to.to_string(),
            requested_date: date,
            observed_date,
            rate,
        }))
    }

    fn zip_single_leg<F>(
        left: &TimeSeries,
        right: &TimeSeries,
        mut combine: F,
    ) -> Result<TimeSeries, SeriesError>
    where
        F: FnMut(NaiveDate, f64, f64) -> Result<f64, SeriesError>,
    {
        TimeSeries::from_iter_checked(PointZip::new(left.iter(), right.iter()).filter_map(|pair| {
            match pair {
                (Some(p), Some(fx)) => {
                    Some(combine(p.date, p.value, fx.value).map(|v| SeriesPoint::new(p.date, v)))
                }
                _ => None,
            }
        }))
    }
}

fn ensure_positive_rate(date: NaiveDate, value: f64) -> Result<(), SeriesError> {
    if value <= 0.0 || !value.is_finite() {
        return Err(SeriesError::InvalidFxRate { date, value });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::series::DaySlot;
    use googletest::prelude::*;
    use marketfeed_cache::DateRange;

    fn d(year: i32, month: u32, day: u32) -> Result<NaiveDate, Box<dyn std::error::Error>> {
        NaiveDate::from_ymd_opt(year, month, day).ok_or_else(|| "invalid date".into())
    }

    #[googletest::test]
    fn convert_series_enforces_strict_exact_date_and_propagates_gap_over_no_trading()
    -> Result<(), Box<dyn std::error::Error>> {
        let equity = DailySeries::try_new(
            vec![
                SeriesPoint::new(d(2025, 1, 1)?, 100.0),
                SeriesPoint::new(d(2025, 1, 2)?, 110.0),
                SeriesPoint::new(d(2025, 1, 3)?, 120.0),
            ],
            vec![DateRange {
                start: d(2025, 1, 1)?,
                end: d(2025, 1, 4)?,
            }],
        )?;
        let eur = DailySeries::try_new(
            vec![
                SeriesPoint::new(d(2025, 1, 1)?, 1.1),
                SeriesPoint::new(d(2025, 1, 4)?, 1.2),
            ],
            vec![
                DateRange {
                    start: d(2025, 1, 1)?,
                    end: d(2025, 1, 2)?,
                },
                DateRange {
                    start: d(2025, 1, 4)?,
                    end: d(2025, 1, 4)?,
                },
            ],
        )?;
        let chf = DailySeries::try_new(
            vec![
                SeriesPoint::new(d(2025, 1, 1)?, 1.25),
                SeriesPoint::new(d(2025, 1, 2)?, 1.25),
                SeriesPoint::new(d(2025, 1, 4)?, 1.25),
            ],
            vec![DateRange {
                start: d(2025, 1, 1)?,
                end: d(2025, 1, 4)?,
            }],
        )?;
        let legs = FxLegs::Cross {
            multiply: eur,
            divide: chf,
        };

        let converted = FxConverter::convert_series(&equity, &legs)?;
        assert_that!(
            converted.value_at(d(2025, 1, 1)?),
            some(near(100.0 * 1.1 / 1.25, 1e-12))
        );
        assert_that!(converted.slot_at(d(2025, 1, 2)?), eq(DaySlot::NoTrading));
        assert_that!(converted.slot_at(d(2025, 1, 3)?), eq(DaySlot::Gap));
        assert_that!(converted.slot_at(d(2025, 1, 4)?), eq(DaySlot::NoTrading));
        Ok(())
    }
}
