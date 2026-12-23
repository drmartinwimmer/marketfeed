pub(crate) mod iterators;
pub(crate) mod sources;

use crate::adjustment::{AdjustedPointsIter, CumulativeFactorSchedule};
use crate::config::{DaySourceInputConfig, EventSourceInputConfig, SymbolConfig};
use crate::error::SeriesError;
use crate::projection::iterators::{
    ActiveSplitsIter, DateFilterIter, DateWindowFilter, DedupByDateIter, KWayMergeIter,
    PositiveValuesIter, ScaleIter,
};
use crate::projection::sources::{
    DaySourceIter, EventSourceIter, open_day_source, open_event_source,
};
use crate::series::{DailySeries, SeriesTrack, TimeSeries};
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed_cache::{DateRange, MarketfeedCache};

/// Unboxed raw per-source `day` pipeline (date-filtered, scaled, deduplicated per day, before
/// positive-price filtering or split un-adjustment).
pub(crate) type DayRawPipelineIter<'a> =
    DedupByDateIter<ScaleIter<DateFilterIter<'a, DaySourceIter>>>;

/// Unboxed normalized per-source `day` pipeline ready for composition or cross-source comparison.
pub(crate) type DayPipelineIter<'a> =
    AdjustedPointsIter<PositiveValuesIter<DayRawPipelineIter<'a>>>;

/// Unboxed raw per-source `dividend`/`split` pipeline (date-filtered, scaled, deduplicated).
pub(crate) type EventRawPipelineIter<'a> =
    DedupByDateIter<ScaleIter<DateFilterIter<'a, EventSourceIter>>>;

/// Unboxed normalized per-source `dividend` pipeline (retains strictly positive payouts).
pub(crate) type DividendPipelineIter<'a> = PositiveValuesIter<EventRawPipelineIter<'a>>;

/// Unboxed normalized per-source `split` pipeline (retains active non-identity split ratios).
pub(crate) type SplitPipelineIter<'a> = ActiveSplitsIter<EventRawPipelineIter<'a>>;

/// Opens the unboxed raw pipeline for a single `day` source (used by value-sanity validation).
///
/// # Errors
///
/// Returns [`SeriesError::Cache`] if the underlying cache query fails.
pub(crate) fn open_day_raw_pipeline<'a, C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    input: &'a DaySourceInputConfig,
    query_range: Option<DateRange>,
    as_of: Option<DateTime<Utc>>,
) -> Result<(DayRawPipelineIter<'a>, Vec<DateRange>), SeriesError> {
    let stream = open_day_source(cache, symbol, input, query_range, as_of)?;
    let filter = DateWindowFilter {
        earliest: input.earliest,
        latest: input.latest,
        query_range,
        exclude_dates: &input.exclude_dates,
        exclude_ranges: &input.exclude_ranges,
    };
    let raw = DedupByDateIter::new(ScaleIter::new(
        DateFilterIter::new(stream.points, filter),
        input.scale,
    ));
    Ok((raw, stream.coverage))
}

/// Opens the full normalized unboxed pipeline for a single `day` source (including positive-value
/// filtering and optional pre-split-adjusted un-adjustment).
///
/// # Errors
///
/// Returns [`SeriesError`] if reading from cache fails.
pub(crate) fn open_day_pipeline<'a, C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    input: &'a DaySourceInputConfig,
    query_range: Option<DateRange>,
    as_of: Option<DateTime<Utc>>,
    unadjust_schedule: &CumulativeFactorSchedule,
) -> Result<(DayPipelineIter<'a>, Vec<DateRange>), SeriesError> {
    let (raw, coverage) = open_day_raw_pipeline(cache, symbol, input, query_range, as_of)?;
    let positive = PositiveValuesIter::new(raw);
    let schedule = if input.split_adjusted {
        unadjust_schedule.clone()
    } else {
        CumulativeFactorSchedule::empty()
    };
    Ok((schedule.apply_iter(positive), coverage))
}

/// Opens the unboxed raw pipeline for a single `dividend` or `split` source.
///
/// # Errors
///
/// Returns [`SeriesError::Cache`] if reading from cache fails.
pub(crate) fn open_event_raw_pipeline<'a, C: MarketfeedCache>(
    cache: &C,
    track: SeriesTrack,
    input: &'a EventSourceInputConfig,
    query_range: Option<DateRange>,
    as_of: Option<DateTime<Utc>>,
) -> Result<EventRawPipelineIter<'a>, SeriesError> {
    let points = open_event_source(cache, track, &input.source, query_range, as_of)?;
    let filter = DateWindowFilter {
        earliest: input.earliest,
        latest: input.latest,
        query_range,
        exclude_dates: &input.exclude_dates,
        exclude_ranges: &input.exclude_ranges,
    };
    Ok(DedupByDateIter::new(ScaleIter::new(
        DateFilterIter::new(points, filter),
        input.scale,
    )))
}

/// Opens the normalized unboxed pipeline for a single `dividend` source.
///
/// # Errors
///
/// Returns [`SeriesError::Cache`] if reading from cache fails.
pub(crate) fn open_dividend_pipeline<'a, C: MarketfeedCache>(
    cache: &C,
    input: &'a EventSourceInputConfig,
    query_range: Option<DateRange>,
    as_of: Option<DateTime<Utc>>,
) -> Result<DividendPipelineIter<'a>, SeriesError> {
    let raw = open_event_raw_pipeline(cache, SeriesTrack::Dividend, input, query_range, as_of)?;
    Ok(PositiveValuesIter::new(raw))
}

/// Opens the normalized unboxed pipeline for a single `split` source.
///
/// # Errors
///
/// Returns [`SeriesError::Cache`] if reading from cache fails.
pub(crate) fn open_split_pipeline<'a, C: MarketfeedCache>(
    cache: &C,
    input: &'a EventSourceInputConfig,
    query_range: Option<DateRange>,
    as_of: Option<DateTime<Utc>>,
) -> Result<SplitPipelineIter<'a>, SeriesError> {
    let raw = open_event_raw_pipeline(cache, SeriesTrack::Split, input, query_range, as_of)?;
    Ok(ActiveSplitsIter::new(raw))
}

/// Builds the un-adjustment schedule for `day` sources marked `split_adjusted: true`.
///
/// # Errors
///
/// Returns [`SeriesError::InvalidSplitFactor`] or [`SeriesError::AdjustmentOverflow`] if splits
/// are invalid.
pub(crate) fn build_unadjust_schedule(
    sources: &[DaySourceInputConfig],
    splits: &TimeSeries,
) -> Result<CumulativeFactorSchedule, SeriesError> {
    if sources.iter().any(|s| s.split_adjusted) && !splits.is_empty() {
        CumulativeFactorSchedule::from_unadjust_splits(splits)
    } else {
        Ok(CumulativeFactorSchedule::empty())
    }
}

/// Composes a symbol's unadjusted `day` track by first-wins K-way merging unboxed per-source
/// pipelines into a sparse [`DailySeries`] paired with canonical coverage spans.
///
/// # Errors
///
/// Returns [`SeriesError`] on cache read, ordering, split un-adjustment, or finite-float errors.
pub(crate) fn project_day<C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    splits: &TimeSeries,
    range: Option<DateRange>,
    as_of: Option<DateTime<Utc>>,
) -> Result<DailySeries, SeriesError> {
    let Some(cfg) = &symbol.day else {
        return Ok(DailySeries::empty());
    };
    let schedule = build_unadjust_schedule(&cfg.sources, splits)?;
    let mut streams = Vec::with_capacity(cfg.sources.len());
    let mut coverage = Vec::new();

    for input in &cfg.sources {
        let effective = intersect_date_window(range, input.earliest, input.latest);
        if matches!(effective, EffectiveRange::Empty) {
            continue;
        }
        let query_range = effective.into_option();
        let (pipeline, src_coverage) =
            open_day_pipeline(cache, symbol, input, query_range, as_of, &schedule)?;
        coverage.extend(src_coverage);
        streams.push(pipeline);
    }

    if streams.is_empty() {
        return Ok(DailySeries::empty());
    }
    let series = TimeSeries::from_iter_checked(KWayMergeIter::new(streams))?;
    Ok(DailySeries::from_series(series, coverage))
}

/// Composes a symbol's sparse `dividend` event track.
///
/// # Errors
///
/// Returns [`SeriesError`] on cache read, ordering, or finite-float errors.
pub(crate) fn project_dividend<C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    range: Option<DateRange>,
    as_of: Option<DateTime<Utc>>,
) -> Result<TimeSeries, SeriesError> {
    let Some(cfg) = &symbol.dividend else {
        return Ok(TimeSeries::empty());
    };
    let mut streams = Vec::with_capacity(cfg.sources.len());
    for input in &cfg.sources {
        let effective = intersect_date_window(range, input.earliest, input.latest);
        if matches!(effective, EffectiveRange::Empty) {
            continue;
        }
        streams.push(open_dividend_pipeline(
            cache,
            input,
            effective.into_option(),
            as_of,
        )?);
    }
    if streams.is_empty() {
        return Ok(TimeSeries::empty());
    }
    TimeSeries::from_iter_checked(KWayMergeIter::new(streams))
}

/// Composes a symbol's sparse `split` event track.
///
/// # Errors
///
/// Returns [`SeriesError`] on cache read, ordering, or finite-float errors.
pub(crate) fn project_split<C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    range: Option<DateRange>,
    as_of: Option<DateTime<Utc>>,
) -> Result<TimeSeries, SeriesError> {
    let Some(cfg) = &symbol.split else {
        return Ok(TimeSeries::empty());
    };
    let mut streams = Vec::with_capacity(cfg.sources.len());
    for input in &cfg.sources {
        let effective = intersect_date_window(range, input.earliest, input.latest);
        if matches!(effective, EffectiveRange::Empty) {
            continue;
        }
        streams.push(open_split_pipeline(
            cache,
            input,
            effective.into_option(),
            as_of,
        )?);
    }
    if streams.is_empty() {
        return Ok(TimeSeries::empty());
    }
    TimeSeries::from_iter_checked(KWayMergeIter::new(streams))
}

enum EffectiveRange {
    Unbounded,
    Bounded(DateRange),
    Empty,
}

impl EffectiveRange {
    const fn into_option(self) -> Option<DateRange> {
        match self {
            Self::Bounded(r) => Some(r),
            Self::Unbounded | Self::Empty => None,
        }
    }
}

fn intersect_date_window(
    requested: Option<DateRange>,
    earliest: Option<NaiveDate>,
    latest: Option<NaiveDate>,
) -> EffectiveRange {
    let start = match (requested.map(|r| r.start), earliest) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    let end = match (requested.map(|r| r.end), latest) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    match (start, end) {
        (Some(s), Some(e)) if s > e => EffectiveRange::Empty,
        (Some(s), Some(e)) => EffectiveRange::Bounded(DateRange { start: s, end: e }),
        _ => EffectiveRange::Unbounded,
    }
}
