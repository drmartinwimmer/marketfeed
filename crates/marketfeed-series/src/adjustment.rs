use crate::error::SeriesError;
use crate::numeric::FloatExt;
use crate::series::{DailySeries, DaySlot, EventSeries, PointZip, SeriesPoint};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use strum::{AsRefStr, Display, EnumString};

/// Price adjustment lens applied to a symbol's daily closing prices.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Hash,
    Deserialize,
    Serialize,
    AsRefStr,
    Display,
    EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum AdjustmentMode {
    /// Unadjusted daily closing prices as composed on the `day` track.
    #[default]
    Raw,
    /// Historical prices scaled by backward-cumulative split factors only (`1 / split_ratio`).
    SplitAdjusted,
    /// Historical prices scaled by backward-cumulative split and dividend factors.
    TotalReturn,
}

/// Precomputed suffix products of chronological multiplicative factors for streaming forward
/// adjustment in `O(N + events)` without cloning the underlying series.
#[derive(Debug, Clone)]
pub(crate) struct CumulativeFactorSchedule {
    /// Chronologically ascending `(event_date, suffix_product)` entries where `suffix_product` is
    /// the product of all factors on and after `event_date`.
    entries: Vec<(NaiveDate, f64)>,
}

impl CumulativeFactorSchedule {
    /// Builds a suffix-product schedule from ascending `(date, factor)` events.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::AdjustmentOverflow`] if multiplying factors produces a non-finite
    /// value.
    pub(crate) fn from_factors(factors: &EventSeries) -> Result<Self, SeriesError> {
        let mut entries = Vec::with_capacity(factors.len());
        let mut cumulative = 1.0_f64;
        for event in factors.points.iter().rev() {
            cumulative = (cumulative * event.value)
                .require_finite(|| SeriesError::AdjustmentOverflow { date: event.date })?;
            entries.push((event.date, cumulative));
        }
        entries.reverse();
        Ok(Self { entries })
    }

    /// Builds a forward-unadjusting schedule directly from raw split ratios `r` so pre-split
    /// prices from split-adjusted feeds are multiplied back by `r` onto the unadjusted baseline.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::InvalidSplitFactor`] or [`SeriesError::AdjustmentOverflow`] on
    /// invalid or overflowing split ratios.
    pub(crate) fn from_unadjust_splits(splits: &EventSeries) -> Result<Self, SeriesError> {
        let mut entries = Vec::with_capacity(splits.len());
        let mut cumulative = 1.0_f64;
        for split in splits.points.iter().rev() {
            if split.value <= 0.0 || !split.value.is_finite() {
                return Err(SeriesError::InvalidSplitFactor {
                    date: split.date,
                    value: split.value,
                });
            }
            cumulative = (cumulative * split.value)
                .require_finite(|| SeriesError::AdjustmentOverflow { date: split.date })?;
            entries.push((split.date, cumulative));
        }
        entries.reverse();
        Ok(Self { entries })
    }

    /// Returns the cumulative factor applicable on `date` (all events strictly after `date`).
    #[must_use]
    pub(crate) fn factor_on(&self, date: NaiveDate) -> f64 {
        let idx = self
            .entries
            .partition_point(|(event_date, _)| *event_date <= date);
        self.entries.get(idx).map_or(1.0, |(_, factor)| *factor)
    }

    /// Wraps an ascending [`SeriesPoint`] iterator to scale each observation on the fly.
    pub(crate) fn apply_iter<I>(self, iter: I) -> AdjustedPointsIter<I>
    where
        I: Iterator<Item = Result<SeriesPoint, SeriesError>>,
    {
        AdjustedPointsIter {
            iter,
            schedule: self,
            cursor: 0,
        }
    }
}

/// Streaming forward iterator multiplying chronologically ascending points by a
/// [`CumulativeFactorSchedule`] in `O(N + events)` without allocating intermediate series.
pub(crate) struct AdjustedPointsIter<I> {
    iter: I,
    schedule: CumulativeFactorSchedule,
    cursor: usize,
}

impl<I> Iterator for AdjustedPointsIter<I>
where
    I: Iterator<Item = Result<SeriesPoint, SeriesError>>,
{
    type Item = Result<SeriesPoint, SeriesError>;

    fn next(&mut self) -> Option<Self::Item> {
        let next = self.iter.next()?;
        let point = match next {
            Ok(p) => p,
            Err(err) => return Some(Err(err)),
        };
        while let Some(&(event_date, _)) = self.schedule.entries.get(self.cursor)
            && event_date <= point.date
        {
            self.cursor += 1;
        }
        let factor = self
            .schedule
            .entries
            .get(self.cursor)
            .map_or(1.0, |&(_, f)| f);
        let adjusted = (point.value * factor)
            .require_finite(|| SeriesError::AdjustmentOverflow { date: point.date });
        Some(adjusted.map(|value| SeriesPoint::new(point.date, value)))
    }
}

/// Pure calculator for corporate-action adjustment factors and backward-propagated price
/// adjustments.
pub(crate) struct AdjustmentCalculator;

impl AdjustmentCalculator {
    /// Computes per-event multiplicative factors for `SplitAdjusted` mode (`1.0 / split_factor`).
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::InvalidSplitFactor`] if any split factor is non-positive or produces
    /// a non-finite reciprocal.
    pub(crate) fn split_factors(splits: &EventSeries) -> Result<EventSeries, SeriesError> {
        let points: Vec<SeriesPoint> = splits
            .iter()
            .map(|point| {
                if point.value <= 0.0 || !point.value.is_finite() {
                    return Err(SeriesError::InvalidSplitFactor {
                        date: point.date,
                        value: point.value,
                    });
                }
                let factor =
                    (1.0 / point.value).require_finite(|| SeriesError::InvalidSplitFactor {
                        date: point.date,
                        value: point.value,
                    })?;
                Ok(SeriesPoint::new(point.date, factor))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(EventSeries::new(points))
    }

    /// Computes combined per-event multiplicative factors for `TotalReturn` mode from unadjusted
    /// `day` closes, `dividends`, and `splits` using a streaming [`PointZip`] merge.
    ///
    /// On a dividend date `t` with unadjusted close `c`, the dividend factor is `(c - d) / c`.
    /// When a split also occurs on `t`, the combined factor is `((c - d) / c) / split_factor`.
    /// Dividends on dates without a positive `Present` close or where `d >= c` are skipped during
    /// factor computation (and surfaced as diagnostics by the validator).
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::InvalidSplitFactor`] or [`SeriesError::AdjustmentOverflow`] if any
    /// computed factor is non-finite.
    pub(crate) fn total_return_factors(
        day: &DailySeries,
        dividends: &EventSeries,
        splits: &EventSeries,
    ) -> Result<EventSeries, SeriesError> {
        let points = PointZip::new(splits.iter(), dividends.iter())
            .filter_map(|pair| Self::combine_event_pair(day, pair).transpose())
            .collect::<Result<Vec<_>, _>>()?;
        Ok(EventSeries::new(points))
    }

    /// Applies backward-propagated multiplicative adjustment `factors` to `day` in place in a
    /// single `O(days + events)` pass.
    ///
    /// Anchors cumulative adjustment at `1.0` on and after the latest corporate action date so the
    /// most recent prices match unadjusted market quotes without forward-division drift.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::AdjustmentOverflow`] if multiplying a price or factors yields a
    /// non-finite float.
    pub(crate) fn apply_backward_in_place(
        day: &mut DailySeries,
        factors: &EventSeries,
    ) -> Result<(), SeriesError> {
        if day.is_empty() || factors.is_empty() {
            return Ok(());
        }
        let Some(start_date) = day.start_date else {
            return Ok(());
        };
        let schedule = CumulativeFactorSchedule::from_factors(factors)?;
        let mut cursor = 0_usize;

        for (offset, slot) in day.slots.iter_mut().enumerate() {
            let DaySlot::Present(price) = *slot else {
                continue;
            };
            let Some(date) = DailySeries::date_at_offset(start_date, offset) else {
                continue;
            };
            while let Some(&(event_date, _)) = schedule.entries.get(cursor)
                && event_date <= date
            {
                cursor += 1;
            }
            let factor = schedule.entries.get(cursor).map_or(1.0, |&(_, f)| f);
            let adjusted =
                (price * factor).require_finite(|| SeriesError::AdjustmentOverflow { date })?;
            *slot = DaySlot::Present(adjusted);
        }
        Ok(())
    }

    /// Computes the cumulative adjustment factor applicable on `date` for single-point queries.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::AdjustmentOverflow`] if cumulative multiplication overflows.
    pub(crate) fn factor_on_date(
        factors: &EventSeries,
        date: NaiveDate,
    ) -> Result<f64, SeriesError> {
        let schedule = CumulativeFactorSchedule::from_factors(factors)?;
        Ok(schedule.factor_on(date))
    }

    fn combine_event_pair(
        day: &DailySeries,
        pair: (Option<SeriesPoint>, Option<SeriesPoint>),
    ) -> Result<Option<SeriesPoint>, SeriesError> {
        match pair {
            (Some(split), None) => {
                Ok(Self::split_only_factor(split)?
                    .map(|factor| SeriesPoint::new(split.date, factor)))
            }
            (None, Some(div)) => Ok(Self::dividend_only_factor(day, div)?
                .map(|factor| SeriesPoint::new(div.date, factor))),
            (Some(split), Some(div)) => {
                let s_factor = Self::split_only_factor(split)?;
                let d_factor = Self::dividend_only_factor(day, div)?;
                let combined =
                    match (s_factor, d_factor) {
                        (Some(s), Some(d)) => Some((s * d).require_finite(|| {
                            SeriesError::AdjustmentOverflow { date: split.date }
                        })?),
                        (Some(s), None) => Some(s),
                        (None, Some(d)) => Some(d),
                        (None, None) => None,
                    };
                Ok(combined.map(|factor| SeriesPoint::new(split.date, factor)))
            }
            (None, None) => Ok(None),
        }
    }

    fn split_only_factor(split: SeriesPoint) -> Result<Option<f64>, SeriesError> {
        if split.value <= 0.0 || !split.value.is_finite() {
            return Ok(None);
        }
        let factor = (1.0 / split.value).require_finite(|| SeriesError::InvalidSplitFactor {
            date: split.date,
            value: split.value,
        })?;
        Ok(Some(factor))
    }

    fn dividend_only_factor(
        day: &DailySeries,
        div: SeriesPoint,
    ) -> Result<Option<f64>, SeriesError> {
        if div.value <= 0.0 || !div.value.is_finite() {
            return Ok(None);
        }
        let Some(DaySlot::Present(close)) = day.get(div.date) else {
            return Ok(None);
        };
        if close <= 0.0 || div.value >= close {
            return Ok(None);
        }
        let factor = ((close - div.value) / close)
            .require_finite(|| SeriesError::AdjustmentOverflow { date: div.date })?;
        Ok(Some(factor))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    fn d(year: i32, month: u32, day: u32) -> Result<NaiveDate, Box<dyn std::error::Error>> {
        NaiveDate::from_ymd_opt(year, month, day).ok_or_else(|| "invalid date".into())
    }

    #[googletest::test]
    fn apply_backward_adjustments_preserves_present_anchor_and_scales_history()
    -> Result<(), Box<dyn std::error::Error>> {
        let day = DailySeries::new(
            d(2025, 1, 1)?,
            vec![
                DaySlot::Present(100.0),
                DaySlot::Present(100.0),
                DaySlot::Present(50.0),
                DaySlot::Present(52.0),
            ],
        );
        let dividends = EventSeries::new(vec![SeriesPoint::new(d(2025, 1, 2)?, 5.0)]);
        let splits = EventSeries::new(vec![SeriesPoint::new(d(2025, 1, 3)?, 2.0)]);

        let mut split_adj = day.clone();
        AdjustmentCalculator::apply_backward_in_place(
            &mut split_adj,
            &AdjustmentCalculator::split_factors(&splits)?,
        )?;
        assert_that!(
            split_adj.get(d(2025, 1, 1)?),
            some(eq(DaySlot::Present(50.0)))
        );
        assert_that!(
            split_adj.get(d(2025, 1, 2)?),
            some(eq(DaySlot::Present(50.0)))
        );
        assert_that!(
            split_adj.get(d(2025, 1, 3)?),
            some(eq(DaySlot::Present(50.0)))
        );
        assert_that!(
            split_adj.get(d(2025, 1, 4)?),
            some(eq(DaySlot::Present(52.0)))
        );

        let mut total_return = day.clone();
        AdjustmentCalculator::apply_backward_in_place(
            &mut total_return,
            &AdjustmentCalculator::total_return_factors(&day, &dividends, &splits)?,
        )?;
        assert_that!(
            total_return.get(d(2025, 1, 1)?).and_then(DaySlot::value),
            some(near(47.5, 1e-12))
        );
        assert_that!(
            total_return.get(d(2025, 1, 2)?).and_then(DaySlot::value),
            some(near(50.0, 1e-12))
        );
        assert_that!(
            total_return.get(d(2025, 1, 3)?).and_then(DaySlot::value),
            some(near(50.0, 1e-12))
        );
        assert_that!(
            total_return.get(d(2025, 1, 4)?).and_then(DaySlot::value),
            some(near(52.0, 1e-12))
        );
        Ok(())
    }

    #[googletest::test]
    fn stream_unadjust_splits_inverts_split_adjusted_feed_exactly()
    -> Result<(), Box<dyn std::error::Error>> {
        let split_adjusted_points = vec![
            SeriesPoint::new(d(2025, 1, 1)?, 25.0),
            SeriesPoint::new(d(2025, 1, 2)?, 25.0),
            SeriesPoint::new(d(2025, 1, 3)?, 26.0),
        ];
        let splits = EventSeries::new(vec![SeriesPoint::new(d(2025, 1, 2)?, 4.0)]);
        let schedule = CumulativeFactorSchedule::from_unadjust_splits(&splits)?;

        let unadjusted: Vec<SeriesPoint> = schedule
            .apply_iter(split_adjusted_points.iter().copied().map(Ok))
            .collect::<Result<Vec<_>, _>>()?;
        assert_that!(
            &unadjusted,
            eq(&vec![
                SeriesPoint::new(d(2025, 1, 1)?, 100.0),
                SeriesPoint::new(d(2025, 1, 2)?, 25.0),
                SeriesPoint::new(d(2025, 1, 3)?, 26.0),
            ])
        );

        let re_adj_schedule =
            CumulativeFactorSchedule::from_factors(&AdjustmentCalculator::split_factors(&splits)?)?;
        let re_adjusted: Vec<SeriesPoint> = re_adj_schedule
            .apply_iter(unadjusted.into_iter().map(Ok))
            .collect::<Result<Vec<_>, _>>()?;
        assert_that!(&re_adjusted, eq(&split_adjusted_points));
        Ok(())
    }
}
