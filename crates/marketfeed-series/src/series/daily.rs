use crate::error::SeriesError;
use crate::series::SeriesPoint;
use chrono::{Datelike, Days, NaiveDate, Weekday};
use marketfeed_cache::DateRange;
use serde::{Deserialize, Serialize};
use strum::{AsRefStr, Display, EnumString};

/// Calendar resampling granularity for downsampling a [`DailySeries`].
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
pub enum Granularity {
    /// Daily observations (no downsampling).
    #[default]
    Day,
    /// ISO Monday-anchored calendar weeks.
    Week,
    /// Calendar months.
    Month,
    /// Calendar years.
    Year,
}

/// Controls whether resampling picks the first or last `Present` observation within each period.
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
pub enum ResampleAnchor {
    /// Pick the earliest `Present` observation in each calendar period.
    First,
    /// Pick the latest `Present` observation in each calendar period.
    #[default]
    Last,
}

/// Single calendar-day slot inside a dense fixed-step [`DailySeries`].
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(tag = "status", content = "value", rename_all = "snake_case")]
pub enum DaySlot {
    /// Observed finite `f64` value for this calendar day.
    Present(f64),
    /// Date was covered by at least one cache span with no trading observation.
    NoTrading,
    /// Date is uncovered in the cache (missing fetch coverage or FX gap).
    Gap,
}

impl DaySlot {
    /// Returns the numeric value if this slot is [`DaySlot::Present`].
    #[must_use]
    pub const fn value(self) -> Option<f64> {
        match self {
            Self::Present(v) => Some(v),
            Self::NoTrading | Self::Gap => None,
        }
    }

    /// Returns `true` if this slot holds a numeric value.
    #[must_use]
    pub const fn is_present(self) -> bool {
        matches!(self, Self::Present(_))
    }

    /// Returns `true` if this slot is an uncovered gap.
    #[must_use]
    pub const fn is_gap(self) -> bool {
        matches!(self, Self::Gap)
    }
}

/// Dense fixed-step calendar-day timeline distinguishing `Present(f64)`, `NoTrading`, and `Gap`.
///
/// When non-empty, `slots[i]` corresponds to `start_date + i days`.
#[derive(Debug, Clone, PartialEq, Default, Deserialize, Serialize)]
pub struct DailySeries {
    /// Inclusive first calendar date (`None` when `slots` is empty).
    pub start_date: Option<NaiveDate>,
    /// Contiguous daily slots starting at `start_date`.
    pub slots: Vec<DaySlot>,
}

impl DailySeries {
    /// Constructs an empty [`DailySeries`].
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            start_date: None,
            slots: Vec::new(),
        }
    }

    /// Constructs a [`DailySeries`] from an explicit start date and slot vector.
    ///
    /// If `slots` is empty, `start_date` is normalized to `None`.
    #[must_use]
    pub fn new(start_date: NaiveDate, slots: Vec<DaySlot>) -> Self {
        if slots.is_empty() {
            Self::empty()
        } else {
            Self {
                start_date: Some(start_date),
                slots,
            }
        }
    }

    /// Constructs a [`DailySeries`] spanning `range` filled with `fill`.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::DateArithmeticOverflow`] if the range length exceeds `usize`.
    pub fn filled(range: DateRange, fill: DaySlot) -> Result<Self, SeriesError> {
        let days = Self::day_offset(range.start, range.end)?
            .checked_add(1)
            .ok_or(SeriesError::DateArithmeticOverflow {
                reference: range.end,
            })?;
        Ok(Self::new(range.start, vec![fill; days]))
    }

    /// Computes the non-negative day offset `target - base`.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::DateArithmeticOverflow`] if `target < base` or the offset overflows
    /// `usize`.
    pub(crate) fn day_offset(base: NaiveDate, target: NaiveDate) -> Result<usize, SeriesError> {
        let delta = target.signed_duration_since(base).num_days();
        usize::try_from(delta)
            .ok()
            .ok_or(SeriesError::DateArithmeticOverflow { reference: target })
    }

    /// Advances `base` by `offset` calendar days.
    #[must_use]
    pub(crate) fn date_at_offset(base: NaiveDate, offset: usize) -> Option<NaiveDate> {
        let days = u64::try_from(offset).ok()?;
        base.checked_add_days(Days::new(days))
    }

    /// Returns the number of calendar days represented in this series.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.slots.len()
    }

    /// Returns `true` if this series contains zero calendar days.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Returns the inclusive calendar-date span of this series, if non-empty.
    #[must_use]
    pub fn date_range(&self) -> Option<DateRange> {
        let start = self.start_date?;
        let last_offset = self.slots.len().checked_sub(1)?;
        let end = Self::date_at_offset(start, last_offset)?;
        Some(DateRange { start, end })
    }

    /// Returns the slot at `date` in `O(1)` time, or `None` if `date` lies outside the series span.
    #[must_use]
    pub fn get(&self, date: NaiveDate) -> Option<DaySlot> {
        let start = self.start_date?;
        if date < start {
            return None;
        }
        let offset = Self::day_offset(start, date).ok()?;
        self.slots.get(offset).copied()
    }

    /// Returns the slot at `date`, treating out-of-range dates as [`DaySlot::Gap`].
    #[must_use]
    pub fn slot_or_gap(&self, date: NaiveDate) -> DaySlot {
        self.get(date).unwrap_or(DaySlot::Gap)
    }

    /// Iterates over every `(NaiveDate, DaySlot)` pair in ascending chronological order.
    pub fn iter(&self) -> impl Iterator<Item = (NaiveDate, DaySlot)> + '_ {
        let start = self.start_date;
        self.slots
            .iter()
            .enumerate()
            .filter_map(move |(idx, slot)| {
                let date = Self::date_at_offset(start?, idx)?;
                Some((date, *slot))
            })
    }

    /// Iterates over all [`DaySlot::Present`] observations in ascending chronological order.
    pub fn present_iter(&self) -> impl Iterator<Item = SeriesPoint> + '_ {
        self.iter().filter_map(|(date, slot)| match slot {
            DaySlot::Present(value) => Some(SeriesPoint::new(date, value)),
            DaySlot::NoTrading | DaySlot::Gap => None,
        })
    }

    /// Returns the earliest and latest dates with [`DaySlot::Present`] values.
    #[must_use]
    pub fn present_date_range(&self) -> Option<DateRange> {
        let start = self.start_date?;
        let first_idx = self.slots.iter().position(|s| s.is_present())?;
        let last_idx = self.slots.iter().rposition(|s| s.is_present())?;
        let first_date = Self::date_at_offset(start, first_idx)?;
        let last_date = Self::date_at_offset(start, last_idx)?;
        Some(DateRange {
            start: first_date,
            end: last_date,
        })
    }

    /// Returns the `Present` point nearest to `date`: exact match if present, otherwise nearest
    /// earlier `Present` point, or earliest available `Present` point if `date` precedes all
    /// observations.
    #[must_use]
    pub fn point_near(&self, date: NaiveDate) -> Option<SeriesPoint> {
        let start = self.start_date?;
        if self.slots.is_empty() {
            return None;
        }
        if date >= start {
            let max_idx = self.slots.len().saturating_sub(1);
            let target_idx = Self::day_offset(start, date)
                .unwrap_or(max_idx)
                .min(max_idx);
            for idx in (0..=target_idx).rev() {
                if let Some(DaySlot::Present(value)) = self.slots.get(idx).copied() {
                    let observed = Self::date_at_offset(start, idx)?;
                    return Some(SeriesPoint::new(observed, value));
                }
            }
        }
        let first_idx = self.slots.iter().position(|s| s.is_present())?;
        let value = self
            .slots
            .get(first_idx)
            .copied()
            .and_then(DaySlot::value)?;
        let observed = Self::date_at_offset(start, first_idx)?;
        Some(SeriesPoint::new(observed, value))
    }

    /// Slices the series to the inclusive `range`, filling any portion outside the current span
    /// with [`DaySlot::Gap`].
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::DateArithmeticOverflow`] if `range` overflows `usize`.
    pub fn slice(&self, range: DateRange) -> Result<Self, SeriesError> {
        let mut sliced = Self::filled(range, DaySlot::Gap)?;
        for (idx, slot) in sliced.slots.iter_mut().enumerate() {
            if let Some(date) = Self::date_at_offset(range.start, idx)
                && let Some(existing) = self.get(date)
            {
                *slot = existing;
            }
        }
        Ok(sliced)
    }

    /// Resamples `Present` observations to the requested [`Granularity`] and [`ResampleAnchor`].
    #[must_use]
    pub fn resample(&self, granularity: Granularity, anchor: ResampleAnchor) -> Vec<SeriesPoint> {
        if granularity == Granularity::Day {
            return self.present_iter().collect();
        }
        let mut out: Vec<SeriesPoint> = Vec::new();
        let mut last_bucket: Option<(i32, u32)> = None;
        for point in self.present_iter() {
            let bucket = Self::period_key(point.date, granularity);
            if last_bucket == Some(bucket) {
                if anchor == ResampleAnchor::Last
                    && let Some(last) = out.last_mut()
                {
                    *last = point;
                }
            } else {
                out.push(point);
                last_bucket = Some(bucket);
            }
        }
        out
    }

    fn period_key(date: NaiveDate, granularity: Granularity) -> (i32, u32) {
        match granularity {
            Granularity::Day => (date.year(), date.ordinal()),
            Granularity::Week => {
                let week_start = date.week(Weekday::Mon).first_day();
                (week_start.year(), week_start.ordinal())
            }
            Granularity::Month => (date.year(), date.month()),
            Granularity::Year => (date.year(), 0),
        }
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
    fn resolve_point_near_prefers_exact_then_earlier_then_earliest()
    -> Result<(), Box<dyn std::error::Error>> {
        let series = DailySeries::new(
            d(2025, 1, 2)?,
            vec![
                DaySlot::Present(10.0),
                DaySlot::NoTrading,
                DaySlot::Gap,
                DaySlot::Present(20.0),
            ],
        );

        assert_that!(
            series.point_near(d(2025, 1, 2)?),
            some(eq(SeriesPoint::new(d(2025, 1, 2)?, 10.0)))
        );
        assert_that!(
            series.point_near(d(2025, 1, 4)?),
            some(eq(SeriesPoint::new(d(2025, 1, 2)?, 10.0)))
        );
        assert_that!(
            series.point_near(d(2025, 1, 1)?),
            some(eq(SeriesPoint::new(d(2025, 1, 2)?, 10.0)))
        );
        assert_that!(
            series.point_near(d(2025, 1, 10)?),
            some(eq(SeriesPoint::new(d(2025, 1, 5)?, 20.0)))
        );
        Ok(())
    }

    #[googletest::test]
    fn resample_daily_series_supports_week_month_year_and_anchors()
    -> Result<(), Box<dyn std::error::Error>> {
        let series = DailySeries::new(
            d(2025, 1, 1)?,
            vec![
                DaySlot::Present(100.0),
                DaySlot::Present(105.0),
                DaySlot::NoTrading,
                DaySlot::NoTrading,
                DaySlot::NoTrading,
                DaySlot::Present(110.0),
            ],
        );

        let weekly_first = series.resample(Granularity::Week, ResampleAnchor::First);
        assert_that!(
            &weekly_first,
            eq(&vec![
                SeriesPoint::new(d(2025, 1, 1)?, 100.0),
                SeriesPoint::new(d(2025, 1, 6)?, 110.0),
            ])
        );

        let weekly_last = series.resample(Granularity::Week, ResampleAnchor::Last);
        assert_that!(
            &weekly_last,
            eq(&vec![
                SeriesPoint::new(d(2025, 1, 2)?, 105.0),
                SeriesPoint::new(d(2025, 1, 6)?, 110.0),
            ])
        );

        let monthly_last = series.resample(Granularity::Month, ResampleAnchor::Last);
        assert_that!(
            &monthly_last,
            eq(&vec![SeriesPoint::new(d(2025, 1, 6)?, 110.0)])
        );
        Ok(())
    }

    #[googletest::test]
    fn roundtrip_day_slot_json_preserves_variants() -> Result<(), Box<dyn std::error::Error>> {
        let slots = vec![DaySlot::Present(123.5), DaySlot::NoTrading, DaySlot::Gap];
        let encoded = serde_json::to_string(&slots)?;
        let decoded: Vec<DaySlot> = serde_json::from_str(&encoded)?;
        assert_that!(&decoded, eq(&slots));
        Ok(())
    }
}
