use crate::error::SeriesError;
use crate::numeric::FloatExt;
use crate::registry::ConversionPath;
use crate::series::{DailySeries, DaySlot, SeriesPoint};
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

/// Pure foreign-exchange conversion over dense [`DailySeries`] and nearest-date point lookups.
pub(crate) struct FxConverter;

impl FxConverter {
    /// Converts `source` strictly by exact calendar date along `path`, given the already-loaded
    /// daily series for every multiply and divide leg.
    ///
    /// - A converted slot is [`DaySlot::Present`] only when `source` and every required FX leg
    ///   are `Present` on that exact date.
    /// - When `source` is `Present` and an FX leg is absent, [`DaySlot::Gap`] propagates over
    ///   [`DaySlot::NoTrading`].
    /// - Non-`Present` source slots (`NoTrading`, `Gap`) are preserved without inventing prices.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::InvalidFxRate`] or [`SeriesError::FxConversionOverflow`] if any FX
    /// leg has a non-positive rate or arithmetic overflows.
    pub(crate) fn convert_series(
        source: &DailySeries,
        path: &ConversionPath,
        multiply_series: &[DailySeries],
        divide_series: &[DailySeries],
    ) -> Result<DailySeries, SeriesError> {
        if path.is_identity() || source.is_empty() {
            return Ok(source.clone());
        }
        let Some(start_date) = source.start_date else {
            return Ok(DailySeries::empty());
        };

        let mut slots = Vec::with_capacity(source.len());
        for (date, slot) in source.iter() {
            let converted = match slot {
                DaySlot::NoTrading => DaySlot::NoTrading,
                DaySlot::Gap => DaySlot::Gap,
                DaySlot::Present(price) => {
                    Self::convert_exact_day(date, price, multiply_series, divide_series)?
                }
            };
            slots.push(converted);
        }

        Ok(DailySeries::new(start_date, slots))
    }

    fn convert_exact_day(
        date: NaiveDate,
        price: f64,
        multiply_series: &[DailySeries],
        divide_series: &[DailySeries],
    ) -> Result<DaySlot, SeriesError> {
        let mut rate = 1.0_f64;
        let mut saw_no_trading = false;

        for leg in multiply_series {
            match leg.slot_or_gap(date) {
                DaySlot::Present(v) if v > 0.0 => {
                    rate =
                        (rate * v).require_finite(|| SeriesError::FxConversionOverflow { date })?;
                }
                DaySlot::Present(v) => {
                    return Err(SeriesError::InvalidFxRate { date, value: v });
                }
                DaySlot::Gap => return Ok(DaySlot::Gap),
                DaySlot::NoTrading => saw_no_trading = true,
            }
        }

        for leg in divide_series {
            match leg.slot_or_gap(date) {
                DaySlot::Present(v) if v > 0.0 => {
                    rate =
                        (rate / v).require_finite(|| SeriesError::FxConversionOverflow { date })?;
                }
                DaySlot::Present(v) => {
                    return Err(SeriesError::InvalidFxRate { date, value: v });
                }
                DaySlot::Gap => return Ok(DaySlot::Gap),
                DaySlot::NoTrading => saw_no_trading = true,
            }
        }

        if saw_no_trading {
            return Ok(DaySlot::NoTrading);
        }

        let converted =
            (price * rate).require_finite(|| SeriesError::FxConversionOverflow { date })?;
        Ok(DaySlot::Present(converted))
    }

    /// Computes a single-date nearest-point exchange rate along `path` on `date`.
    ///
    /// Returns `Ok(None)` if any required FX leg has no `Present` observations.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::InvalidFxRate`] or [`SeriesError::FxConversionOverflow`] if any leg
    /// has a non-positive rate or overflows.
    pub(crate) fn rate_near(
        from: &str,
        to: &str,
        date: NaiveDate,
        path: &ConversionPath,
        multiply_series: &[DailySeries],
        divide_series: &[DailySeries],
    ) -> Result<Option<ResolvedExchangeRate>, SeriesError> {
        if path.is_identity() {
            return Ok(Some(ResolvedExchangeRate {
                from: from.to_string(),
                to: to.to_string(),
                requested_date: date,
                observed_date: date,
                rate: 1.0,
            }));
        }

        let mut rate = 1.0_f64;
        let mut earliest_observed: Option<NaiveDate> = None;

        for leg in multiply_series {
            let Some(SeriesPoint {
                date: obs_date,
                value,
            }) = leg.point_near(date)
            else {
                return Ok(None);
            };
            if value <= 0.0 || !value.is_finite() {
                return Err(SeriesError::InvalidFxRate {
                    date: obs_date,
                    value,
                });
            }
            rate = (rate * value)
                .require_finite(|| SeriesError::FxConversionOverflow { date: obs_date })?;
            earliest_observed = Some(match earliest_observed {
                Some(prev) => prev.min(obs_date),
                None => obs_date,
            });
        }

        for leg in divide_series {
            let Some(SeriesPoint {
                date: obs_date,
                value,
            }) = leg.point_near(date)
            else {
                return Ok(None);
            };
            if value <= 0.0 || !value.is_finite() {
                return Err(SeriesError::InvalidFxRate {
                    date: obs_date,
                    value,
                });
            }
            rate = (rate / value)
                .require_finite(|| SeriesError::FxConversionOverflow { date: obs_date })?;
            earliest_observed = Some(match earliest_observed {
                Some(prev) => prev.min(obs_date),
                None => obs_date,
            });
        }

        Ok(Some(ResolvedExchangeRate {
            from: from.to_string(),
            to: to.to_string(),
            requested_date: date,
            observed_date: earliest_observed.unwrap_or(date),
            rate,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{SeriesConfig, SymbolConfig};
    use crate::registry::SymbolRegistry;
    use googletest::prelude::*;

    fn d(year: i32, month: u32, day: u32) -> Result<NaiveDate, Box<dyn std::error::Error>> {
        NaiveDate::from_ymd_opt(year, month, day).ok_or_else(|| "invalid date".into())
    }

    fn sym(name: &str, base: &str) -> SymbolConfig {
        SymbolConfig {
            symbol: name.to_string(),
            base: base.to_string(),
            display: None,
            aliases: Vec::new(),
            day: None,
            dividend: None,
            split: None,
            note: None,
        }
    }

    #[googletest::test]
    fn convert_series_enforces_strict_exact_date_and_propagates_gap_over_no_trading()
    -> Result<(), Box<dyn std::error::Error>> {
        let reg = SymbolRegistry::build(&SeriesConfig {
            symbols: vec![sym("USD", "USD"), sym("EUR", "USD"), sym("CHF", "USD")],
        })?;
        let path = reg.conversion_path(reg.resolve_id("EUR")?, reg.resolve_id("CHF")?)?;

        let equity = DailySeries::new(
            d(2025, 1, 1)?,
            vec![
                DaySlot::Present(100.0),
                DaySlot::Present(110.0),
                DaySlot::Present(120.0),
                DaySlot::NoTrading,
            ],
        );
        let eur = DailySeries::new(
            d(2025, 1, 1)?,
            vec![
                DaySlot::Present(1.1),
                DaySlot::NoTrading,
                DaySlot::Gap,
                DaySlot::Present(1.2),
            ],
        );
        let chf = DailySeries::new(
            d(2025, 1, 1)?,
            vec![
                DaySlot::Present(1.25),
                DaySlot::Present(1.25),
                DaySlot::NoTrading,
                DaySlot::Present(1.25),
            ],
        );

        let converted = FxConverter::convert_series(&equity, &path, &[eur], &[chf])?;
        assert_that!(
            converted.get(d(2025, 1, 1)?).and_then(DaySlot::value),
            some(near(100.0 * 1.1 / 1.25, 1e-12))
        );
        assert_that!(converted.get(d(2025, 1, 2)?), some(eq(DaySlot::NoTrading)));
        assert_that!(converted.get(d(2025, 1, 3)?), some(eq(DaySlot::Gap)));
        assert_that!(converted.get(d(2025, 1, 4)?), some(eq(DaySlot::NoTrading)));
        Ok(())
    }
}
