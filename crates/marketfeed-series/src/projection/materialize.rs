use crate::error::SeriesError;
use crate::projection::iterators::TrackItem;
use crate::series::{DailySeries, DaySlot, EventSeries, SeriesPoint, SeriesTrack};
use crate::validation::ValidationDiagnostic;
use chrono::NaiveDate;
use marketfeed_cache::DateRange;

/// Materializes a streaming [`TrackItem`] iterator and merged disjoint coverage ranges into a
/// single dense fixed-step [`DailySeries`] in `O(N + days)` without intermediate series copies.
///
/// Any [`TrackItem::Diagnostic`] items encountered in the stream are appended to `diagnostics`.
///
/// # Errors
///
/// Propagates stream errors or [`SeriesError::DateArithmeticOverflow`].
pub(crate) fn materialize_daily<I>(
    stream: I,
    coverage: &[DateRange],
    requested_range: Option<DateRange>,
    symbol: &str,
    diagnostics: Option<&mut Vec<ValidationDiagnostic>>,
) -> Result<DailySeries, SeriesError>
where
    I: Iterator<Item = Result<TrackItem, SeriesError>>,
{
    let mut point_stream = PointExtractor {
        stream,
        symbol,
        track: SeriesTrack::Day,
        diagnostics,
    };

    let mut next_point = point_stream.next_point()?;
    let first_cov_start = coverage.first().map(|r| r.start);

    let start_date = match requested_range {
        Some(req) => req.start,
        None => match (next_point.map(|p| p.date), first_cov_start) {
            (Some(p), Some(c)) => p.min(c),
            (Some(p), None) => p,
            (None, Some(c)) => c,
            (None, None) => return Ok(DailySeries::empty()),
        },
    };

    let fixed_end = requested_range.map(|r| r.end);
    if let Some(end) = fixed_end
        && start_date > end
    {
        drain_remaining_points(&mut point_stream)?;
        return Ok(DailySeries::empty());
    }

    let capacity = match fixed_end {
        Some(end) => DailySeries::day_offset(start_date, end)?
            .checked_add(1)
            .ok_or(SeriesError::DateArithmeticOverflow { reference: end })?,
        None => 0,
    };
    let mut slots = Vec::with_capacity(capacity);
    let mut current_date = start_date;
    let mut cov_idx = 0_usize;

    while should_continue_scan(current_date, fixed_end, next_point, coverage, cov_idx) {
        while let Some(pt) = next_point
            && pt.date < current_date
        {
            next_point = point_stream.next_point()?;
        }
        while let Some(cov) = coverage.get(cov_idx)
            && cov.end < current_date
        {
            cov_idx += 1;
        }

        let slot = if let Some(pt) = next_point
            && pt.date == current_date
        {
            next_point = point_stream.next_point()?;
            DaySlot::Present(pt.value)
        } else if let Some(cov) = coverage.get(cov_idx)
            && current_date >= cov.start
            && current_date <= cov.end
        {
            DaySlot::NoTrading
        } else {
            DaySlot::Gap
        };
        slots.push(slot);

        let Some(next_day) = current_date.succ_opt() else {
            if fixed_end.is_some_and(|end| current_date == end) {
                break;
            }
            return Err(SeriesError::DateArithmeticOverflow {
                reference: current_date,
            });
        };
        current_date = next_day;
    }

    drain_remaining_points(&mut point_stream)?;
    Ok(DailySeries::new(start_date, slots))
}

/// Materializes a streaming [`TrackItem`] iterator into a sparse [`EventSeries`] in a single pass.
///
/// # Errors
///
/// Propagates any stream error.
pub(crate) fn materialize_events<I>(
    stream: I,
    symbol: &str,
    track: SeriesTrack,
    mut diagnostics: Option<&mut Vec<ValidationDiagnostic>>,
) -> Result<EventSeries, SeriesError>
where
    I: Iterator<Item = Result<TrackItem, SeriesError>>,
{
    let mut points = Vec::new();
    for item in stream {
        match item? {
            TrackItem::Point(pt) => points.push(pt),
            TrackItem::Diagnostic(kind) => {
                if let Some(out) = diagnostics.as_deref_mut() {
                    out.push(ValidationDiagnostic::new(symbol, track, kind));
                }
            }
        }
    }
    Ok(EventSeries::new(points))
}

fn should_continue_scan(
    current_date: NaiveDate,
    fixed_end: Option<NaiveDate>,
    next_point: Option<SeriesPoint>,
    coverage: &[DateRange],
    cov_idx: usize,
) -> bool {
    match fixed_end {
        Some(end) => current_date <= end,
        None => next_point.is_some() || cov_idx < coverage.len(),
    }
}

fn drain_remaining_points<I>(extractor: &mut PointExtractor<'_, I>) -> Result<(), SeriesError>
where
    I: Iterator<Item = Result<TrackItem, SeriesError>>,
{
    while extractor.next_point()?.is_some() {}
    Ok(())
}

struct PointExtractor<'a, I> {
    stream: I,
    symbol: &'a str,
    track: SeriesTrack,
    diagnostics: Option<&'a mut Vec<ValidationDiagnostic>>,
}

impl<I> PointExtractor<'_, I>
where
    I: Iterator<Item = Result<TrackItem, SeriesError>>,
{
    fn next_point(&mut self) -> Result<Option<SeriesPoint>, SeriesError> {
        for item in self.stream.by_ref() {
            match item? {
                TrackItem::Point(pt) => return Ok(Some(pt)),
                TrackItem::Diagnostic(kind) => {
                    if let Some(out) = self.diagnostics.as_deref_mut() {
                        out.push(ValidationDiagnostic::new(self.symbol, self.track, kind));
                    }
                }
            }
        }
        Ok(None)
    }
}
