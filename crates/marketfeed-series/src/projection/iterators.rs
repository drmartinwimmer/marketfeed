use crate::config::ExcludedDateRangeConfig;
use crate::error::SeriesError;
use crate::numeric::FloatExt;
use crate::series::SeriesPoint;
use chrono::NaiveDate;
use marketfeed_cache::DateRange;
use std::cmp::Ordering;
use std::iter::Peekable;

/// Concrete calendar-date inclusion predicate combining source bounds, query range, and explicit
/// exclusions without requiring a boxed closure.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DateWindowFilter<'a> {
    pub(crate) earliest: Option<NaiveDate>,
    pub(crate) latest: Option<NaiveDate>,
    pub(crate) query_range: Option<DateRange>,
    pub(crate) exclude_dates: &'a [NaiveDate],
    pub(crate) exclude_ranges: &'a [ExcludedDateRangeConfig],
}

impl DateWindowFilter<'_> {
    /// Returns `true` if `date` lies within all configured bounds and outside explicit exclusions.
    #[must_use]
    pub(crate) fn accepts(&self, date: NaiveDate) -> bool {
        if let Some(e) = self.earliest
            && date < e
        {
            return false;
        }
        if let Some(l) = self.latest
            && date > l
        {
            return false;
        }
        if let Some(q) = self.query_range
            && (date < q.start || date > q.end)
        {
            return false;
        }
        if self.exclude_dates.contains(&date) {
            return false;
        }
        !self
            .exclude_ranges
            .iter()
            .any(|range| date >= range.start && date <= range.end)
    }
}

/// Filters a chronological point stream according to a [`DateWindowFilter`].
pub(crate) struct DateFilterIter<'a, I> {
    iter: I,
    filter: DateWindowFilter<'a>,
}

impl<'a, I> DateFilterIter<'a, I> {
    pub(crate) const fn new(iter: I, filter: DateWindowFilter<'a>) -> Self {
        Self { iter, filter }
    }
}

impl<I> Iterator for DateFilterIter<'_, I>
where
    I: Iterator<Item = Result<SeriesPoint, SeriesError>>,
{
    type Item = Result<SeriesPoint, SeriesError>;

    fn next(&mut self) -> Option<Self::Item> {
        for item in self.iter.by_ref() {
            match item {
                Ok(pt) if self.filter.accepts(pt.date) => return Some(Ok(pt)),
                Ok(_) => {}
                Err(err) => return Some(Err(err)),
            }
        }
        None
    }
}

/// Multiplies every point in a stream by an optional finite positive scale factor.
pub(crate) struct ScaleIter<I> {
    iter: I,
    scale: Option<f64>,
}

impl<I> ScaleIter<I> {
    pub(crate) const fn new(iter: I, scale: Option<f64>) -> Self {
        Self { iter, scale }
    }
}

impl<I> Iterator for ScaleIter<I>
where
    I: Iterator<Item = Result<SeriesPoint, SeriesError>>,
{
    type Item = Result<SeriesPoint, SeriesError>;

    fn next(&mut self) -> Option<Self::Item> {
        let item = self.iter.next()?;
        let Some(scale) = self.scale else {
            return Some(item);
        };
        Some(item.and_then(|pt| {
            let scaled =
                (pt.value * scale).require_finite(|| SeriesError::ScaledValueOverflow {
                    date: pt.date,
                    value: pt.value,
                    scale,
                })?;
            Ok(SeriesPoint::new(pt.date, scaled))
        }))
    }
}

/// Streaming deduplicator over a chronologically sorted point stream that retains the latest
/// observation per calendar date and fails fast with [`SeriesError::UnsortedSeries`] if dates
/// ever decrease.
pub(crate) struct DedupByDateIter<I> {
    iter: I,
    pending: Option<SeriesPoint>,
}

impl<I> DedupByDateIter<I> {
    pub(crate) const fn new(iter: I) -> Self {
        Self {
            iter,
            pending: None,
        }
    }
}

impl<I> Iterator for DedupByDateIter<I>
where
    I: Iterator<Item = Result<SeriesPoint, SeriesError>>,
{
    type Item = Result<SeriesPoint, SeriesError>;

    fn next(&mut self) -> Option<Self::Item> {
        for item in self.iter.by_ref() {
            let next_pt = match item {
                Ok(pt) => pt,
                Err(err) => return Some(Err(err)),
            };
            match self.pending {
                None => self.pending = Some(next_pt),
                Some(prev) => match next_pt.date.cmp(&prev.date) {
                    Ordering::Less => {
                        return Some(Err(SeriesError::UnsortedSeries {
                            prev_date: prev.date,
                            next_date: next_pt.date,
                        }));
                    }
                    Ordering::Equal => self.pending = Some(next_pt),
                    Ordering::Greater => {
                        self.pending = Some(next_pt);
                        return Some(Ok(prev));
                    }
                },
            }
        }
        self.pending.take().map(Ok)
    }
}

/// Retains only strictly positive (`value > 0.0`) observations from a stream (used for daily
/// closing prices and positive cash dividends).
pub(crate) struct PositiveValuesIter<I> {
    iter: I,
}

impl<I> PositiveValuesIter<I> {
    pub(crate) const fn new(iter: I) -> Self {
        Self { iter }
    }
}

impl<I> Iterator for PositiveValuesIter<I>
where
    I: Iterator<Item = Result<SeriesPoint, SeriesError>>,
{
    type Item = Result<SeriesPoint, SeriesError>;

    fn next(&mut self) -> Option<Self::Item> {
        for item in self.iter.by_ref() {
            match item {
                Ok(pt) if pt.value > 0.0 => return Some(Ok(pt)),
                Ok(_) => {}
                Err(err) => return Some(Err(err)),
            }
        }
        None
    }
}

/// Retains only active stock splits (`value > 0.0 && value != 1.0`, skipping `1.0` no-split EOD
/// rows).
pub(crate) struct ActiveSplitsIter<I> {
    iter: I,
}

impl<I> ActiveSplitsIter<I> {
    pub(crate) const fn new(iter: I) -> Self {
        Self { iter }
    }
}

impl<I> Iterator for ActiveSplitsIter<I>
where
    I: Iterator<Item = Result<SeriesPoint, SeriesError>>,
{
    type Item = Result<SeriesPoint, SeriesError>;

    fn next(&mut self) -> Option<Self::Item> {
        for item in self.iter.by_ref() {
            match item {
                Ok(pt) if pt.value > 0.0 && !pt.value.approx_eq(1.0, 1e-12) => {
                    return Some(Ok(pt));
                }
                Ok(_) => {}
                Err(err) => return Some(Err(err)),
            }
        }
        None
    }
}

/// Unboxed first-wins K-way streaming merge iterator over priority-ordered chronological streams.
///
/// On each date where one or more streams have an observation, yields the observation from the
/// highest-priority (earliest-indexed) stream and advances all lower-priority streams on that date.
pub(crate) struct KWayMergeIter<I>
where
    I: Iterator<Item = Result<SeriesPoint, SeriesError>>,
{
    sources: Vec<Peekable<I>>,
}

impl<I> KWayMergeIter<I>
where
    I: Iterator<Item = Result<SeriesPoint, SeriesError>>,
{
    pub(crate) fn new(sources: Vec<I>) -> Self {
        Self {
            sources: sources.into_iter().map(Iterator::peekable).collect(),
        }
    }
}

impl<I> Iterator for KWayMergeIter<I>
where
    I: Iterator<Item = Result<SeriesPoint, SeriesError>>,
{
    type Item = Result<SeriesPoint, SeriesError>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut min_date: Option<NaiveDate> = None;
        for src in &mut self.sources {
            match src.peek() {
                Some(Err(_)) => return src.next(),
                Some(Ok(pt)) => {
                    min_date = Some(match min_date {
                        Some(curr) => curr.min(pt.date),
                        None => pt.date,
                    });
                }
                None => {}
            }
        }

        let target_date = min_date?;
        let mut winner: Option<SeriesPoint> = None;

        for src in &mut self.sources {
            if matches!(src.peek(), Some(Ok(pt)) if pt.date == target_date)
                && let Some(Ok(pt)) = src.next()
                && winner.is_none()
            {
                winner = Some(pt);
            }
        }

        winner.map(Ok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    fn pt(day: u32, value: f64) -> Result<SeriesPoint, Box<dyn std::error::Error>> {
        let date = NaiveDate::from_ymd_opt(2025, 1, day).ok_or("invalid date")?;
        Ok(SeriesPoint::new(date, value))
    }

    #[googletest::test]
    fn dedup_by_date_retains_latest_and_rejects_unsorted_input()
    -> Result<(), Box<dyn std::error::Error>> {
        let raw = vec![
            Ok(pt(1, 10.0)?),
            Ok(pt(1, 11.0)?),
            Ok(pt(2, 20.0)?),
            Ok(pt(3, 30.0)?),
            Ok(pt(3, 31.0)?),
            Ok(pt(3, 32.0)?),
        ];
        let deduped: Vec<SeriesPoint> =
            DedupByDateIter::new(raw.into_iter()).collect::<Result<Vec<_>, _>>()?;
        assert_that!(
            &deduped,
            eq(&vec![pt(1, 11.0)?, pt(2, 20.0)?, pt(3, 32.0)?])
        );

        let unsorted = vec![Ok(pt(3, 30.0)?), Ok(pt(1, 10.0)?)];
        let err_res: Result<Vec<SeriesPoint>, SeriesError> =
            DedupByDateIter::new(unsorted.into_iter()).collect();
        assert_that!(err_res, err(pat!(SeriesError::UnsortedSeries { .. })));
        Ok(())
    }

    #[googletest::test]
    fn kway_merge_iter_uses_first_wins_priority() -> Result<(), Box<dyn std::error::Error>> {
        let high = vec![Ok(pt(2, 250.0)?), Ok(pt(4, 400.0)?)];
        let mid = vec![Ok(pt(1, 100.0)?), Ok(pt(2, 200.0)?)];
        let low = vec![Ok(pt(2, 210.0)?), Ok(pt(3, 300.0)?)];

        let merged: Vec<SeriesPoint> =
            KWayMergeIter::new(vec![high.into_iter(), mid.into_iter(), low.into_iter()])
                .collect::<Result<Vec<_>, _>>()?;

        assert_that!(
            &merged,
            eq(&vec![
                pt(1, 100.0)?,
                pt(2, 250.0)?,
                pt(3, 300.0)?,
                pt(4, 400.0)?,
            ])
        );
        Ok(())
    }
}
