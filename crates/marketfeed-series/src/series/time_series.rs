use crate::error::SeriesError;
use crate::series::SeriesPoint;
use chrono::{Datelike, NaiveDate, Weekday};
use marketfeed_cache::DateRange;
use serde::{Deserialize, Serialize};
use strum::{AsRefStr, Display, EnumString};

/// Calendar resampling granularity for downsampling a [`TimeSeries`] or [`DailySeries`].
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

/// Controls whether resampling picks the first or last observation within each calendar period.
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
    /// Pick the earliest observation in each calendar period.
    First,
    /// Pick the latest observation in each calendar period.
    #[default]
    Last,
}

#[derive(Deserialize)]
struct TimeSeriesWire {
    points: Vec<SeriesPoint>,
}

impl TryFrom<TimeSeriesWire> for TimeSeries {
    type Error = SeriesError;

    fn try_from(wire: TimeSeriesWire) -> Result<Self, Self::Error> {
        Self::try_new(wire.points)
    }
}

/// Sparse chronological time series guaranteed by construction to contain strictly ascending,
/// unique calendar dates (`points[i].date < points[i + 1].date`).
#[derive(Debug, Clone, PartialEq, Default, Deserialize, Serialize)]
#[serde(try_from = "TimeSeriesWire")]
pub struct TimeSeries {
    points: Vec<SeriesPoint>,
}

impl TimeSeries {
    /// Constructs an empty [`TimeSeries`].
    #[must_use]
    pub const fn empty() -> Self {
        Self { points: Vec::new() }
    }

    /// Constructs a [`TimeSeries`] after verifying that all points are strictly ascending by date.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::UnsortedSeries`] if any adjacent points are out of order or share
    /// the same calendar date.
    pub fn try_new(points: Vec<SeriesPoint>) -> Result<Self, SeriesError> {
        for pair in points.windows(2) {
            if let [prev, next] = *pair
                && next.date <= prev.date
            {
                return Err(SeriesError::UnsortedSeries {
                    prev_date: prev.date,
                    next_date: next.date,
                });
            }
        }
        Ok(Self { points })
    }

    /// Collects a fallible point stream into a [`TimeSeries`], verifying strict ascending date
    /// order on every element without an extra pass.
    ///
    /// # Errors
    ///
    /// Propagates stream errors or returns [`SeriesError::UnsortedSeries`] on ordering violations.
    pub(crate) fn from_iter_checked<I>(iter: I) -> Result<Self, SeriesError>
    where
        I: IntoIterator<Item = Result<SeriesPoint, SeriesError>>,
    {
        let mut points: Vec<SeriesPoint> = Vec::new();
        for item in iter {
            let pt = item?;
            if let Some(prev) = points.last()
                && pt.date <= prev.date
            {
                return Err(SeriesError::UnsortedSeries {
                    prev_date: prev.date,
                    next_date: pt.date,
                });
            }
            points.push(pt);
        }
        Ok(Self { points })
    }

    /// Returns the strictly ascending observation slice.
    #[must_use]
    pub fn points(&self) -> &[SeriesPoint] {
        &self.points
    }

    /// Consumes the series and returns its underlying strictly ascending points.
    #[must_use]
    pub fn into_points(self) -> Vec<SeriesPoint> {
        self.points
    }

    /// Returns `true` if this series contains zero observations.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// Returns the number of observations in this series.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.points.len()
    }

    /// Iterates over all observations in strictly ascending chronological order.
    pub fn iter(&self) -> impl Iterator<Item = SeriesPoint> + '_ {
        self.points.iter().copied()
    }

    /// Returns the inclusive span between the earliest and latest observation dates, if non-empty.
    #[must_use]
    pub fn date_range(&self) -> Option<DateRange> {
        let first = self.points.first()?.date;
        let last = self.points.last()?.date;
        Some(DateRange {
            start: first,
            end: last,
        })
    }

    /// Returns the value on exact `date` in `O(log N)` time, if present.
    #[must_use]
    pub fn value_at(&self, date: NaiveDate) -> Option<f64> {
        let idx = self.points.binary_search_by_key(&date, |p| p.date).ok()?;
        self.points.get(idx).map(|p| p.value)
    }

    /// Returns the point nearest to `date` in `O(log N)` time: exact match if present, otherwise
    /// nearest earlier observation, or earliest available observation if `date` precedes all
    /// points.
    #[must_use]
    pub fn point_near(&self, date: NaiveDate) -> Option<SeriesPoint> {
        if self.points.is_empty() {
            return None;
        }
        let idx = self.points.partition_point(|p| p.date < date);
        match self.points.get(idx).copied() {
            Some(pt) if pt.date == date => Some(pt),
            _ if idx == 0 => self.points.first().copied(),
            _ => self.points.get(idx - 1).copied(),
        }
    }

    /// Returns a new [`TimeSeries`] restricted to observations within inclusive `range`.
    #[must_use]
    pub fn slice(&self, range: DateRange) -> Self {
        let start = self.points.partition_point(|p| p.date < range.start);
        let end = self.points.partition_point(|p| p.date <= range.end);
        let points = self.points.get(start..end).unwrap_or_default().to_vec();
        Self { points }
    }

    /// Resamples observations to the requested [`Granularity`] and [`ResampleAnchor`].
    #[must_use]
    pub fn resample(&self, granularity: Granularity, anchor: ResampleAnchor) -> Vec<SeriesPoint> {
        if granularity == Granularity::Day {
            return self.points.clone();
        }
        let mut out: Vec<SeriesPoint> = Vec::new();
        let mut last_bucket: Option<(i32, u32)> = None;
        for point in self.iter() {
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

    /// Transforms observation values in place without altering dates (preserving the strict
    /// ascending date invariant).
    pub(crate) fn map_values_in_place<F>(&mut self, mut f: F) -> Result<(), SeriesError>
    where
        F: FnMut(NaiveDate, f64) -> Result<f64, SeriesError>,
    {
        for point in &mut self.points {
            point.value = f(point.date, point.value)?;
        }
        Ok(())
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
    fn reject_unsorted_and_duplicate_dates_on_construction_and_deserialization()
    -> Result<(), Box<dyn std::error::Error>> {
        let unsorted = vec![
            SeriesPoint::new(d(2025, 1, 2)?, 10.0),
            SeriesPoint::new(d(2025, 1, 1)?, 11.0),
        ];
        assert_that!(
            TimeSeries::try_new(unsorted),
            err(pat!(SeriesError::UnsortedSeries { .. }))
        );

        let duplicate = vec![
            SeriesPoint::new(d(2025, 1, 2)?, 10.0),
            SeriesPoint::new(d(2025, 1, 2)?, 11.0),
        ];
        assert_that!(
            TimeSeries::try_new(duplicate),
            err(pat!(SeriesError::UnsortedSeries { .. }))
        );

        let bad_json =
            r#"{"points":[{"date":"2025-01-03","value":10.0},{"date":"2025-01-01","value":9.0}]}"#;
        let decoded: Result<TimeSeries, _> = serde_json::from_str(bad_json);
        assert_that!(decoded, err(anything()));
        Ok(())
    }

    #[googletest::test]
    fn resolve_point_near_prefers_exact_then_earlier_then_earliest()
    -> Result<(), Box<dyn std::error::Error>> {
        let series = TimeSeries::try_new(vec![
            SeriesPoint::new(d(2025, 1, 2)?, 10.0),
            SeriesPoint::new(d(2025, 1, 5)?, 20.0),
        ])?;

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
    fn resample_time_series_supports_week_month_year_and_anchors()
    -> Result<(), Box<dyn std::error::Error>> {
        let series = TimeSeries::try_new(vec![
            SeriesPoint::new(d(2025, 1, 1)?, 100.0),
            SeriesPoint::new(d(2025, 1, 2)?, 105.0),
            SeriesPoint::new(d(2025, 1, 6)?, 110.0),
        ])?;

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
}
