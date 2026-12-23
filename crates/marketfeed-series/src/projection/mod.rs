pub(crate) mod iterators;
mod materialize;
pub(crate) mod sources;

use crate::adjustment::CumulativeFactorSchedule;
use crate::config::{
    DEFAULT_DISCREPANCY_TOLERANCE, DaySourceInputConfig, EventSourceInputConfig, EventTrackConfig,
    SourceMode, SymbolConfig,
};
use crate::error::SeriesError;
use crate::projection::iterators::{
    BoxedPointIter, BoxedTrackIter, CombineIter, DateFilterIter, DedupByDateIter, ScaleIter,
    ValueFilterIter,
};
use crate::projection::materialize::{materialize_daily, materialize_events};
use crate::projection::sources::{
    accepts_date_window, day_source_label, event_source_label, merge_coverage_ranges,
    open_day_source, open_event_source,
};
use crate::series::{DailySeries, EventSeries, SeriesTrack};
use crate::validation::ValidationDiagnostic;
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed_cache::{DateRange, MarketfeedCache};
use std::iter;

/// Composes a symbol's unadjusted `day` track by chaining per-source streaming iterators and
/// materializing the final dense [`DailySeries`] once.
///
/// # Errors
///
/// Returns [`SeriesError`] on cache read, date arithmetic, split un-adjustment, or finite-float
/// errors.
pub(crate) fn project_day<C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    splits: &EventSeries,
    range: Option<DateRange>,
    as_of: Option<DateTime<Utc>>,
) -> Result<DailySeries, SeriesError> {
    compose_day(cache, symbol, splits, range, as_of, None)
}

/// Composes a symbol's unadjusted `day` track while streaming source-level validation diagnostics
/// (`NonPositivePrice`, `CrossSourceDiscrepancy`, `CrossSourceMissingPoint`) into `diagnostics`.
///
/// # Errors
///
/// Returns [`SeriesError`] on cache read, date arithmetic, split un-adjustment, or finite-float
/// errors.
pub(crate) fn project_day_validated<C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    splits: &EventSeries,
    as_of: Option<DateTime<Utc>>,
    diagnostics: &mut Vec<ValidationDiagnostic>,
) -> Result<DailySeries, SeriesError> {
    compose_day(cache, symbol, splits, None, as_of, Some(diagnostics))
}

/// Composes a symbol's sparse `dividend` event track.
///
/// # Errors
///
/// Returns [`SeriesError`] on cache read or finite-float errors.
pub(crate) fn project_dividend<C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    range: Option<DateRange>,
    as_of: Option<DateTime<Utc>>,
) -> Result<EventSeries, SeriesError> {
    compose_event_track(
        cache,
        symbol,
        SeriesTrack::Dividend,
        symbol.dividend.as_ref(),
        range,
        as_of,
        None,
    )
}

/// Composes a symbol's sparse `dividend` track while streaming source-level diagnostics into
/// `diagnostics`.
///
/// # Errors
///
/// Returns [`SeriesError`] on cache read or finite-float errors.
pub(crate) fn project_dividend_validated<C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    as_of: Option<DateTime<Utc>>,
    diagnostics: &mut Vec<ValidationDiagnostic>,
) -> Result<EventSeries, SeriesError> {
    compose_event_track(
        cache,
        symbol,
        SeriesTrack::Dividend,
        symbol.dividend.as_ref(),
        None,
        as_of,
        Some(diagnostics),
    )
}

/// Composes a symbol's sparse `split` event track.
///
/// # Errors
///
/// Returns [`SeriesError`] on cache read or finite-float errors.
pub(crate) fn project_split<C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    range: Option<DateRange>,
    as_of: Option<DateTime<Utc>>,
) -> Result<EventSeries, SeriesError> {
    compose_event_track(
        cache,
        symbol,
        SeriesTrack::Split,
        symbol.split.as_ref(),
        range,
        as_of,
        None,
    )
}

/// Composes a symbol's sparse `split` track while streaming source-level diagnostics into
/// `diagnostics`.
///
/// # Errors
///
/// Returns [`SeriesError`] on cache read or finite-float errors.
pub(crate) fn project_split_validated<C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    as_of: Option<DateTime<Utc>>,
    diagnostics: &mut Vec<ValidationDiagnostic>,
) -> Result<EventSeries, SeriesError> {
    compose_event_track(
        cache,
        symbol,
        SeriesTrack::Split,
        symbol.split.as_ref(),
        None,
        as_of,
        Some(diagnostics),
    )
}

fn compose_day<C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    splits: &EventSeries,
    range: Option<DateRange>,
    as_of: Option<DateTime<Utc>>,
    diagnostics: Option<&mut Vec<ValidationDiagnostic>>,
) -> Result<DailySeries, SeriesError> {
    let Some(cfg) = &symbol.day else {
        return Ok(DailySeries::empty());
    };
    let collecting_diagnostics = diagnostics.is_some();
    let tolerance = cfg
        .validator
        .discrepancy_tolerance
        .unwrap_or(DEFAULT_DISCREPANCY_TOLERANCE);

    let unadjust_schedule = if cfg.sources.iter().any(|s| s.split_adjusted) && !splits.is_empty() {
        Some(CumulativeFactorSchedule::from_unadjust_splits(splits)?)
    } else {
        None
    };

    let mut composed: Option<BoxedTrackIter<'_>> = None;
    let mut coverage = Vec::new();
    let mut had_contributing_source = false;

    for input in &cfg.sources {
        if input.mode == SourceMode::Skip
            || (!collecting_diagnostics && input.mode == SourceMode::Validate)
        {
            continue;
        }
        let effective = intersect_date_window(range, input.earliest, input.latest);
        if matches!(effective, EffectiveRange::Empty) {
            continue;
        }
        let query_range = effective.into_option();
        let source_stream = open_day_source(cache, symbol, input, query_range, as_of)?;
        if input.mode != SourceMode::Validate {
            had_contributing_source = true;
            coverage.extend(source_stream.coverage);
        }

        let transformed = build_day_source_iter(
            source_stream.points,
            input,
            query_range,
            unadjust_schedule.as_ref(),
            collecting_diagnostics,
        );
        let validation_ctx =
            collecting_diagnostics.then(|| (day_source_label(&input.source), tolerance));

        composed = Some(match composed {
            None if input.mode == SourceMode::Validate => Box::new(CombineIter::new(
                iter::empty(),
                transformed,
                SourceMode::Validate,
                validation_ctx,
            )),
            None => transformed,
            Some(prev) => Box::new(CombineIter::new(
                prev,
                transformed,
                input.mode,
                validation_ctx,
            )),
        });
    }

    let Some(stream) = composed else {
        return Ok(DailySeries::empty());
    };
    merge_coverage_ranges(&mut coverage);
    let materialize_range = if had_contributing_source { range } else { None };
    materialize_daily(
        stream,
        &coverage,
        materialize_range,
        &symbol.symbol,
        diagnostics,
    )
}

fn build_day_source_iter<'a>(
    points: BoxedPointIter<'static>,
    input: &'a DaySourceInputConfig,
    query_range: Option<DateRange>,
    unadjust_schedule: Option<&CumulativeFactorSchedule>,
    collecting_diagnostics: bool,
) -> BoxedTrackIter<'a> {
    let filtered = DateFilterIter::new(points, move |date| {
        accepts_date_window(
            date,
            input.earliest,
            input.latest,
            query_range,
            &input.exclude_dates,
            &input.exclude_ranges,
        )
    });

    let scaled: BoxedPointIter<'a> = match input.scale {
        Some(scale) => Box::new(ScaleIter::new(filtered, scale)),
        None => Box::new(filtered),
    };

    let deduped: BoxedPointIter<'a> = Box::new(DedupByDateIter::new(scaled));

    let normalized: BoxedPointIter<'a> = match (input.split_adjusted, unadjust_schedule) {
        (true, Some(schedule)) => Box::new(schedule.clone().apply_iter(deduped)),
        _ => deduped,
    };

    let label = collecting_diagnostics.then(|| day_source_label(&input.source));
    Box::new(ValueFilterIter::new(normalized, SeriesTrack::Day, label))
}

fn compose_event_track<C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    track: SeriesTrack,
    track_cfg: Option<&EventTrackConfig>,
    range: Option<DateRange>,
    as_of: Option<DateTime<Utc>>,
    diagnostics: Option<&mut Vec<ValidationDiagnostic>>,
) -> Result<EventSeries, SeriesError> {
    let Some(cfg) = track_cfg else {
        return Ok(EventSeries::empty());
    };
    let collecting_diagnostics = diagnostics.is_some();
    let tolerance = cfg
        .validator
        .discrepancy_tolerance
        .unwrap_or(DEFAULT_DISCREPANCY_TOLERANCE);

    let mut composed: Option<BoxedTrackIter<'_>> = None;

    for input in &cfg.sources {
        if input.mode == SourceMode::Skip
            || (!collecting_diagnostics && input.mode == SourceMode::Validate)
        {
            continue;
        }
        let effective = intersect_date_window(range, input.earliest, input.latest);
        if matches!(effective, EffectiveRange::Empty) {
            continue;
        }
        let query_range = effective.into_option();
        let raw_points = open_event_source(cache, track, &input.source, query_range, as_of)?;
        let transformed = build_event_source_iter(
            raw_points,
            track,
            input,
            query_range,
            collecting_diagnostics,
        );
        let validation_ctx =
            collecting_diagnostics.then(|| (event_source_label(&input.source), tolerance));

        composed = Some(match composed {
            None if input.mode == SourceMode::Validate => Box::new(CombineIter::new(
                iter::empty(),
                transformed,
                SourceMode::Validate,
                validation_ctx,
            )),
            None => transformed,
            Some(prev) => Box::new(CombineIter::new(
                prev,
                transformed,
                input.mode,
                validation_ctx,
            )),
        });
    }

    let Some(stream) = composed else {
        return Ok(EventSeries::empty());
    };
    materialize_events(stream, &symbol.symbol, track, diagnostics)
}

fn build_event_source_iter<'a>(
    points: BoxedPointIter<'static>,
    track: SeriesTrack,
    input: &'a EventSourceInputConfig,
    query_range: Option<DateRange>,
    collecting_diagnostics: bool,
) -> BoxedTrackIter<'a> {
    let filtered = DateFilterIter::new(points, move |date| {
        accepts_date_window(
            date,
            input.earliest,
            input.latest,
            query_range,
            &input.exclude_dates,
            &input.exclude_ranges,
        )
    });

    let scaled: BoxedPointIter<'a> = match input.scale {
        Some(scale) => Box::new(ScaleIter::new(filtered, scale)),
        None => Box::new(filtered),
    };

    let deduped = DedupByDateIter::new(scaled);
    let label = collecting_diagnostics.then(|| event_source_label(&input.source));
    Box::new(ValueFilterIter::new(deduped, track, label))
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
