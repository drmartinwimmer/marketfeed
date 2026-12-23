use crate::config::{
    DaySourceInputConfig, DaySourceKind, EventSourceKind, ExcludedDateRangeConfig,
    ManualPointConfig, SymbolConfig,
};
use crate::error::SeriesError;
use crate::numeric::DecimalExt;
use crate::projection::iterators::BoxedPointIter;
use crate::series::{SeriesPoint, SeriesTrack};
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use marketfeed::oxr::OxrRates;
use marketfeed_cache::{CoverageSpan, DateRange, MarketfeedCache, TimeSpan, TimestampRange};

/// Streaming output of a single projected `day` source before composition.
pub(crate) struct DaySourceStream {
    /// Chronologically ascending raw price observations from the source.
    pub(crate) points: BoxedPointIter<'static>,
    /// Effective covered date intervals (clamped to window and with exclusions removed).
    pub(crate) coverage: Vec<DateRange>,
}

/// Formats a stable human-readable identifier for a configured `day` source.
#[must_use]
pub(crate) fn day_source_label(source: &DaySourceKind) -> String {
    match source {
        DaySourceKind::MarketstackEod { symbol, exchange } => match exchange {
            Some(ex) => format!("marketstack_eod:{symbol}@{ex}"),
            None => format!("marketstack_eod:{symbol}"),
        },
        DaySourceKind::CoinmarketcapQuote {
            symbol,
            convert,
            asset_id,
        } => match asset_id {
            Some(id) => format!("coinmarketcap_quote:{symbol}#{id}/{convert}"),
            None => format!("coinmarketcap_quote:{symbol}/{convert}"),
        },
        DaySourceKind::Oxr { currency, oxr_base } => format!("oxr:{currency}/{oxr_base}"),
        DaySourceKind::Xetra { source_key } => format!("xetra:{source_key}"),
        DaySourceKind::Investing { source_key } => format!("investing:{source_key}"),
        DaySourceKind::Manual { .. } => "manual".to_string(),
    }
}

/// Formats a stable human-readable identifier for a configured `dividend` or `split` source.
#[must_use]
pub(crate) fn event_source_label(source: &EventSourceKind) -> String {
    match source {
        EventSourceKind::MarketstackEod { symbol, exchange } => match exchange {
            Some(ex) => format!("marketstack_eod:{symbol}@{ex}"),
            None => format!("marketstack_eod:{symbol}"),
        },
        EventSourceKind::Manual { .. } => "manual".to_string(),
    }
}

/// Opens a streaming `day` source iterator and its effective covered date intervals.
///
/// # Errors
///
/// Returns [`SeriesError::Cache`] if the underlying cache query fails.
pub(crate) fn open_day_source<C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    input: &DaySourceInputConfig,
    query_range: Option<DateRange>,
    as_of: Option<DateTime<Utc>>,
) -> Result<DaySourceStream, SeriesError> {
    match &input.source {
        DaySourceKind::MarketstackEod {
            symbol: ms_sym,
            exchange,
        } => {
            let res = cache.marketstack_eod(ms_sym, query_range, as_of)?;
            let coverage = effective_coverage(&res.coverage, input, query_range);
            let exchange_filter = exchange.clone();
            let points = Box::new(res.records.into_iter().filter_map(move |rec| {
                if let Some(ex) = exchange_filter.as_deref()
                    && rec.value.exchange != ex
                {
                    return None;
                }
                let close = rec.value.close?;
                let date = rec.value.date.date_naive();
                Some(close.to_finite_f64().map(|v| SeriesPoint::new(date, v)))
            }));
            Ok(DaySourceStream { points, coverage })
        }
        DaySourceKind::CoinmarketcapQuote {
            symbol: cmc_sym,
            convert,
            asset_id,
        } => {
            let ts_range = query_range.and_then(date_range_to_ts_range);
            let res = cache.coinmarketcap_quotes(cmc_sym, ts_range, as_of)?;
            let coverage = effective_coverage(&res.coverage, input, query_range);
            let convert_key = convert.clone();
            let target_id = *asset_id;
            let points = Box::new(res.records.into_iter().filter_map(move |rec| {
                if let Some(id) = target_id
                    && rec.value.id != id
                {
                    return None;
                }
                let quote = rec.value.quote.get(&convert_key)?;
                let price = quote.price?;
                let ts = quote
                    .last_updated
                    .or(rec.value.last_updated)
                    .unwrap_or(rec.fetched_at);
                let date = ts.date_naive();
                Some(price.to_finite_f64().map(|v| SeriesPoint::new(date, v)))
            }));
            Ok(DaySourceStream { points, coverage })
        }
        DaySourceKind::Oxr { currency, oxr_base } => {
            let res = cache.oxr_rates(oxr_base, query_range, as_of)?;
            let coverage = effective_coverage(&res.coverage, input, query_range);
            let currency_key = currency.clone();
            let target_base = symbol.base.clone();
            let points = Box::new(res.records.into_iter().filter_map(move |rec| {
                let date = DateTime::<Utc>::from_timestamp(rec.value.timestamp, 0)?.date_naive();
                oxr_price_in_base(&rec.value, &currency_key, &target_base, date).transpose()
            }));
            Ok(DaySourceStream { points, coverage })
        }
        DaySourceKind::Xetra { source_key } => {
            let res = cache.xetra_entries(source_key, query_range, as_of)?;
            let coverage = effective_coverage(&res.coverage, input, query_range);
            let points = Box::new(res.records.into_iter().map(|rec| {
                let date = rec.value.date;
                rec.value
                    .close
                    .to_finite_f64()
                    .map(|v| SeriesPoint::new(date, v))
            }));
            Ok(DaySourceStream { points, coverage })
        }
        DaySourceKind::Investing { source_key } => {
            let res = cache.investing_entries(source_key, query_range, as_of)?;
            let coverage = effective_coverage(&res.coverage, input, query_range);
            let points = Box::new(res.records.into_iter().filter_map(|rec| {
                let price = rec.value.price?;
                let date = rec.value.date;
                Some(price.to_finite_f64().map(|v| SeriesPoint::new(date, v)))
            }));
            Ok(DaySourceStream { points, coverage })
        }
        DaySourceKind::Manual { points } => Ok(DaySourceStream {
            points: manual_point_iter(points),
            coverage: Vec::new(),
        }),
    }
}

/// Opens a streaming sparse event (`dividend` or `split`) source iterator.
///
/// # Errors
///
/// Returns [`SeriesError::Cache`] if the underlying cache query fails.
pub(crate) fn open_event_source<C: MarketfeedCache>(
    cache: &C,
    track: SeriesTrack,
    source: &EventSourceKind,
    query_range: Option<DateRange>,
    as_of: Option<DateTime<Utc>>,
) -> Result<BoxedPointIter<'static>, SeriesError> {
    match source {
        EventSourceKind::MarketstackEod { symbol, exchange } => {
            let res = cache.marketstack_eod(symbol, query_range, as_of)?;
            let exchange_filter = exchange.clone();
            let iter = res.records.into_iter().filter_map(move |rec| {
                if let Some(ex) = exchange_filter.as_deref()
                    && rec.value.exchange != ex
                {
                    return None;
                }
                let raw = match track {
                    SeriesTrack::Dividend => rec.value.dividend,
                    SeriesTrack::Split => rec.value.split_factor,
                    SeriesTrack::Day | SeriesTrack::Adjustment => None,
                }?;
                let date = rec.value.date.date_naive();
                Some(raw.to_finite_f64().map(|v| SeriesPoint::new(date, v)))
            });
            Ok(Box::new(iter))
        }
        EventSourceKind::Manual { points } => Ok(manual_point_iter(points)),
    }
}

fn manual_point_iter(points: &[ManualPointConfig]) -> BoxedPointIter<'static> {
    let mut sorted: Vec<SeriesPoint> = points
        .iter()
        .map(|p| SeriesPoint::new(p.date, p.value))
        .collect();
    if !sorted.is_sorted_by_key(|p| p.date) {
        sorted.sort_by_key(|p| p.date);
    }
    Box::new(sorted.into_iter().map(Ok))
}

fn oxr_price_in_base(
    rates: &OxrRates,
    currency: &str,
    target_base: &str,
    date: NaiveDate,
) -> Result<Option<SeriesPoint>, SeriesError> {
    let Some(cur_dec) = rates.rates.get(currency).copied() else {
        return Ok(None);
    };
    let cur_rate = cur_dec.to_finite_f64()?;
    if cur_rate <= 0.0 {
        return Ok(Some(SeriesPoint::new(date, cur_rate)));
    }
    if target_base == rates.base {
        return Ok(Some(SeriesPoint::new(date, 1.0 / cur_rate)));
    }
    let Some(target_dec) = rates.rates.get(target_base).copied() else {
        return Ok(None);
    };
    let target_rate = target_dec.to_finite_f64()?;
    if target_rate <= 0.0 {
        return Ok(Some(SeriesPoint::new(date, target_rate)));
    }
    Ok(Some(SeriesPoint::new(date, target_rate / cur_rate)))
}

fn effective_coverage(
    coverage: &[CoverageSpan],
    input: &DaySourceInputConfig,
    query_range: Option<DateRange>,
) -> Vec<DateRange> {
    let mut ranges: Vec<DateRange> = coverage
        .iter()
        .filter_map(|span| {
            let raw = match span.span {
                TimeSpan::Dates(r) => r,
                TimeSpan::Timestamps(ts) => DateRange {
                    start: ts.start.date_naive(),
                    end: ts.end.date_naive(),
                },
            };
            clamp_range(raw, input.earliest, input.latest, query_range)
        })
        .collect();

    for &ex_date in &input.exclude_dates {
        subtract_excluded_range(
            &mut ranges,
            DateRange {
                start: ex_date,
                end: ex_date,
            },
        );
    }
    for ex in &input.exclude_ranges {
        subtract_excluded_range(
            &mut ranges,
            DateRange {
                start: ex.start,
                end: ex.end,
            },
        );
    }
    merge_coverage_ranges(&mut ranges);
    ranges
}

fn clamp_range(
    raw: DateRange,
    earliest: Option<NaiveDate>,
    latest: Option<NaiveDate>,
    query_range: Option<DateRange>,
) -> Option<DateRange> {
    let mut start = raw.start;
    let mut end = raw.end;
    if let Some(e) = earliest {
        start = start.max(e);
    }
    if let Some(l) = latest {
        end = end.min(l);
    }
    if let Some(q) = query_range {
        start = start.max(q.start);
        end = end.min(q.end);
    }
    (start <= end).then_some(DateRange { start, end })
}

fn subtract_excluded_range(ranges: &mut Vec<DateRange>, excluded: DateRange) {
    let mut updated = Vec::with_capacity(ranges.len());
    for r in ranges.drain(..) {
        if excluded.end < r.start || excluded.start > r.end {
            updated.push(r);
            continue;
        }
        if excluded.start > r.start
            && let Some(left_end) = excluded.start.pred_opt()
        {
            updated.push(DateRange {
                start: r.start,
                end: left_end,
            });
        }
        if excluded.end < r.end
            && let Some(right_start) = excluded.end.succ_opt()
        {
            updated.push(DateRange {
                start: right_start,
                end: r.end,
            });
        }
    }
    *ranges = updated;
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

/// Checks whether `date` lies within optional inclusive bounds and outside explicit exclusions.
#[must_use]
pub(crate) fn accepts_date_window(
    date: NaiveDate,
    earliest: Option<NaiveDate>,
    latest: Option<NaiveDate>,
    query_range: Option<DateRange>,
    exclude_dates: &[NaiveDate],
    exclude_ranges: &[ExcludedDateRangeConfig],
) -> bool {
    if let Some(e) = earliest
        && date < e
    {
        return false;
    }
    if let Some(l) = latest
        && date > l
    {
        return false;
    }
    if let Some(q) = query_range
        && (date < q.start || date > q.end)
    {
        return false;
    }
    if exclude_dates.contains(&date) {
        return false;
    }
    !exclude_ranges
        .iter()
        .any(|range| date >= range.start && date <= range.end)
}

fn date_range_to_ts_range(range: DateRange) -> Option<TimestampRange> {
    let start = range
        .start
        .and_hms_opt(0, 0, 0)
        .map(|n| Utc.from_utc_datetime(&n))?;
    let end = range
        .end
        .and_hms_opt(23, 59, 59)
        .map(|n| Utc.from_utc_datetime(&n))?;
    Some(TimestampRange { start, end })
}
