use crate::error::SeriesError;
use crate::series::{Granularity, ResampleAnchor, SeriesPoint, TimeSeries};
use chrono::NaiveDate;
use marketfeed_cache::DateRange;
use serde::{Deserialize, Serialize};
use std::iter;

/// Calendar-day slot status derived from a [`DailySeries`] for a specific date.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(tag = "status", content = "value", rename_all = "snake_case")]
pub enum DaySlot {
    /// Observed finite `f64` value for this calendar day.
    Present(f64),
    /// Date is covered by at least one cache span with no trading observation.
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

#[derive(Deserialize)]
struct DailySeriesWire {
    points: Vec<SeriesPoint>,
    #[serde(default)]
    coverage: Vec<DateRange>,
}

impl TryFrom<DailySeriesWire> for DailySeries {
    type Error = SeriesError;

    fn try_from(wire: DailySeriesWire) -> Result<Self, Self::Error> {
        Self::try_new(wire.points, wire.coverage)
    }
}

/// Sparse strictly ascending daily price series paired with canonical disjoint cache coverage
/// spans so callers can distinguish `Present(f64)`, `NoTrading`, and `Gap` without storing
/// weekend/holiday slots.
#[derive(Debug, Clone, PartialEq, Default, Deserialize, Serialize)]
#[serde(try_from = "DailySeriesWire")]
pub struct DailySeries {
    #[serde(flatten)]
    series: TimeSeries,
    coverage: Vec<DateRange>,
}

impl DailySeries {
    /// Constructs an empty [`DailySeries`].
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            series: TimeSeries::empty(),
            coverage: Vec::new(),
        }
    }

    /// Constructs a [`DailySeries`] from strictly ascending points and coverage spans (which are
    /// normalized into canonical sorted disjoint order).
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::UnsortedSeries`] if `points` are not strictly ascending by date.
    pub fn try_new(
        points: Vec<SeriesPoint>,
        mut coverage: Vec<DateRange>,
    ) -> Result<Self, SeriesError> {
        let series = TimeSeries::try_new(points)?;
        merge_coverage_ranges(&mut coverage);
        Ok(Self { series, coverage })
    }

    /// Constructs a [`DailySeries`] from an already-validated [`TimeSeries`] and coverage spans.
    #[must_use]
    pub(crate) fn from_series(series: TimeSeries, mut coverage: Vec<DateRange>) -> Self {
        merge_coverage_ranges(&mut coverage);
        Self { series, coverage }
    }

    /// Returns the underlying strictly ascending [`TimeSeries`] of observations.
    #[must_use]
    pub const fn series(&self) -> &TimeSeries {
        &self.series
    }

    /// Transforms observation values in place without altering dates or coverage.
    pub(crate) fn map_values_in_place<F>(&mut self, f: F) -> Result<(), SeriesError>
    where
        F: FnMut(NaiveDate, f64) -> Result<f64, SeriesError>,
    {
        self.series.map_values_in_place(f)
    }

    /// Returns the strictly ascending slice of present observations.
    #[must_use]
    pub fn points(&self) -> &[SeriesPoint] {
        self.series.points()
    }

    /// Returns the canonical sorted disjoint covered date spans.
    #[must_use]
    pub fn coverage(&self) -> &[DateRange] {
        &self.coverage
    }

    /// Returns the number of present observations in this series.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.series.len()
    }

    /// Returns `true` if this series has neither observations nor coverage spans.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.series.is_empty() && self.coverage.is_empty()
    }

    /// Iterates over all present observations in strictly ascending chronological order.
    pub fn iter(&self) -> impl Iterator<Item = SeriesPoint> + '_ {
        self.series.iter()
    }

    /// Returns the inclusive outer calendar span covering both observations and coverage spans.
    #[must_use]
    pub fn date_range(&self) -> Option<DateRange> {
        let p = self.series.date_range();
        let c = self
            .coverage
            .first()
            .zip(self.coverage.last())
            .map(|(first, last)| DateRange {
                start: first.start,
                end: last.end,
            });
        match (p, c) {
            (Some(a), Some(b)) => Some(DateRange {
                start: a.start.min(b.start),
                end: a.end.max(b.end),
            }),
            (a, b) => a.or(b),
        }
    }

    /// Returns the earliest and latest dates with present observations.
    #[must_use]
    pub fn present_date_range(&self) -> Option<DateRange> {
        self.series.date_range()
    }

    /// Returns the observed value on exact `date`, if present.
    #[must_use]
    pub fn value_at(&self, date: NaiveDate) -> Option<f64> {
        self.series.value_at(date)
    }

    /// Resolves the [`DaySlot`] status (`Present`, `NoTrading`, or `Gap`) at `date` in `O(log N)`.
    #[must_use]
    pub fn slot_at(&self, date: NaiveDate) -> DaySlot {
        if let Some(value) = self.series.value_at(date) {
            return DaySlot::Present(value);
        }
        if self.is_covered(date) {
            DaySlot::NoTrading
        } else {
            DaySlot::Gap
        }
    }

    /// Returns `true` if `date` falls within any canonical coverage span in `O(log spans)`.
    #[must_use]
    pub fn is_covered(&self, date: NaiveDate) -> bool {
        let idx = self.coverage.partition_point(|r| r.end < date);
        self.coverage
            .get(idx)
            .is_some_and(|r| date >= r.start && date <= r.end)
    }

    /// Returns all uncovered [`DateRange`] gap runs strictly inside `self.date_range()`, accounting
    /// for both coverage spans and present observations (e.g. inline manual points).
    #[must_use]
    pub fn gaps(&self) -> Vec<DateRange> {
        let Some(outer) = self.date_range() else {
            return Vec::new();
        };

        // Any date that is either covered by a cache span or has a present observation is not a gap.
        let mut non_gap: Vec<DateRange> =
            Vec::with_capacity(self.coverage.len() + self.series.len());
        non_gap.extend(self.coverage.iter().copied());
        for pt in self.series.iter() {
            if !self.is_covered(pt.date) {
                non_gap.push(DateRange {
                    start: pt.date,
                    end: pt.date,
                });
            }
        }
        merge_coverage_ranges(&mut non_gap);

        let mut gaps = Vec::new();
        let mut cursor = outer.start;
        for span in non_gap {
            if span.start > cursor
                && let Some(gap_end) = span.start.pred_opt()
            {
                gaps.push(DateRange {
                    start: cursor,
                    end: gap_end,
                });
            }
            let Some(next) = span.end.succ_opt() else {
                return gaps;
            };
            cursor = cursor.max(next);
        }
        if cursor <= outer.end {
            gaps.push(DateRange {
                start: cursor,
                end: outer.end,
            });
        }
        gaps
    }

    /// Returns the nearest present observation to `date` in `O(log N)` time.
    #[must_use]
    pub fn point_near(&self, date: NaiveDate) -> Option<SeriesPoint> {
        self.series.point_near(date)
    }

    /// Returns a new [`DailySeries`] restricted to inclusive `range` (slicing both points and
    /// coverage spans).
    #[must_use]
    pub fn slice(&self, range: DateRange) -> Self {
        let series = self.series.slice(range);
        let coverage = clamp_coverage_ranges(&self.coverage, range);
        Self { series, coverage }
    }

    /// Resamples present observations to the requested [`Granularity`] and [`ResampleAnchor`].
    #[must_use]
    pub fn resample(&self, granularity: Granularity, anchor: ResampleAnchor) -> Vec<SeriesPoint> {
        self.series.resample(granularity, anchor)
    }

    /// Lazily yields `(NaiveDate, DaySlot)` for every calendar day in inclusive `range`.
    pub fn dense_iter(&self, range: DateRange) -> impl Iterator<Item = (NaiveDate, DaySlot)> + '_ {
        iter::successors(
            (range.start <= range.end).then_some(range.start),
            move |&date| date.succ_opt().filter(|&next| next <= range.end),
        )
        .map(move |date| (date, self.slot_at(date)))
    }
}

/// Sorts and coalesces overlapping or adjacent [`DateRange`] spans into canonical disjoint order.
pub(crate) fn merge_coverage_ranges(ranges: &mut Vec<DateRange>) {
    if ranges.len() <= 1 {
        return;
    }
    ranges.sort();
    let mut merged: Vec<DateRange> = Vec::with_capacity(ranges.len());
    for range in ranges.drain(..) {
        if let Some(last) = merged.last_mut()
            && last
                .end
                .succ_opt()
                .is_some_and(|next_day| range.start <= next_day)
        {
            last.end = last.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    *ranges = merged;
}

/// Computes the exact intersection of two canonical sorted disjoint coverage span slices in
/// `O(len(a) + len(b))`.
#[must_use]
pub(crate) fn intersect_coverage_ranges(a: &[DateRange], b: &[DateRange]) -> Vec<DateRange> {
    let mut out = Vec::new();
    let mut i = 0_usize;
    let mut j = 0_usize;
    while let (Some(&ra), Some(&rb)) = (a.get(i), b.get(j)) {
        let start = ra.start.max(rb.start);
        let end = ra.end.min(rb.end);
        if start <= end {
            out.push(DateRange { start, end });
        }
        if ra.end < rb.end {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

fn clamp_coverage_ranges(ranges: &[DateRange], bounds: DateRange) -> Vec<DateRange> {
    ranges
        .iter()
        .filter_map(|r| {
            let start = r.start.max(bounds.start);
            let end = r.end.min(bounds.end);
            (start <= end).then_some(DateRange { start, end })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    fn d(year: i32, month: u32, day: u32) -> Result<NaiveDate, Box<dyn std::error::Error>> {
        NaiveDate::from_ymd_opt(year, month, day).ok_or_else(|| "invalid date".into())
    }

    #[googletest::test]
    fn daily_series_distinguishes_present_no_trading_and_gaps_sparsely()
    -> Result<(), Box<dyn std::error::Error>> {
        let series = DailySeries::try_new(
            vec![
                SeriesPoint::new(d(2025, 1, 1)?, 100.0),
                SeriesPoint::new(d(2025, 1, 5)?, 105.0),
            ],
            vec![
                DateRange {
                    start: d(2025, 1, 1)?,
                    end: d(2025, 1, 2)?,
                },
                DateRange {
                    start: d(2025, 1, 5)?,
                    end: d(2025, 1, 6)?,
                },
            ],
        )?;

        assert_that!(series.slot_at(d(2025, 1, 1)?), eq(DaySlot::Present(100.0)));
        assert_that!(series.slot_at(d(2025, 1, 2)?), eq(DaySlot::NoTrading));
        assert_that!(series.slot_at(d(2025, 1, 3)?), eq(DaySlot::Gap));
        assert_that!(series.slot_at(d(2025, 1, 4)?), eq(DaySlot::Gap));
        assert_that!(series.slot_at(d(2025, 1, 5)?), eq(DaySlot::Present(105.0)));
        assert_that!(series.slot_at(d(2025, 1, 6)?), eq(DaySlot::NoTrading));

        assert_that!(
            &series.gaps(),
            eq(&vec![DateRange {
                start: d(2025, 1, 3)?,
                end: d(2025, 1, 4)?,
            }])
        );

        let encoded = serde_json::to_string(&series)?;
        let decoded: DailySeries = serde_json::from_str(&encoded)?;
        assert_that!(&decoded, eq(&series));
        Ok(())
    }

    #[googletest::test]
    fn intersect_coverage_ranges_computes_exact_overlap() -> Result<(), Box<dyn std::error::Error>>
    {
        let a = [DateRange {
            start: d(2025, 1, 1)?,
            end: d(2025, 1, 10)?,
        }];
        let b = [
            DateRange {
                start: d(2025, 1, 1)?,
                end: d(2025, 1, 3)?,
            },
            DateRange {
                start: d(2025, 1, 6)?,
                end: d(2025, 1, 12)?,
            },
        ];

        assert_that!(
            &intersect_coverage_ranges(&a, &b),
            eq(&vec![
                DateRange {
                    start: d(2025, 1, 1)?,
                    end: d(2025, 1, 3)?,
                },
                DateRange {
                    start: d(2025, 1, 6)?,
                    end: d(2025, 1, 10)?,
                },
            ])
        );
        Ok(())
    }
}
