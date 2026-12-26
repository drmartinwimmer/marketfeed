use crate::config::{
    DaySourceInputConfig, DaySourceKind, EventSourceKind, ManualPointConfig, SymbolConfig,
};
use crate::error::SeriesError;
use crate::numeric::DecimalExt;
use crate::series::{SeriesPoint, SeriesTrack, merge_coverage_ranges};
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use marketfeed::coinmarketcap::CoinmarketcapAssetQuote;
use marketfeed::investing::InvestingEntry;
use marketfeed::marketstack::MarketstackEodEntry;
use marketfeed::oxr::OxrRates;
use marketfeed::xetra::XetraEntry;
use marketfeed_cache::{
    CachedRecord, CoverageSpan, DateRange, MarketfeedCache, TimeSpan, TimestampRange,
};
use std::vec;

/// Concrete, unboxed iterator yielding chronological observations from any `day` source provider.
pub(crate) enum DaySourceIter {
    Marketstack {
        records: vec::IntoIter<CachedRecord<MarketstackEodEntry>>,
        exchange: Option<String>,
    },
    Coinmarketcap {
        records: vec::IntoIter<CachedRecord<CoinmarketcapAssetQuote>>,
        convert: String,
        asset_id: Option<u64>,
    },
    Oxr {
        records: vec::IntoIter<CachedRecord<OxrRates>>,
        currency: String,
        target_base: String,
    },
    Xetra {
        records: vec::IntoIter<CachedRecord<XetraEntry>>,
    },
    Investing {
        records: vec::IntoIter<CachedRecord<InvestingEntry>>,
    },
    Manual {
        points: vec::IntoIter<SeriesPoint>,
    },
}

impl Iterator for DaySourceIter {
    type Item = Result<SeriesPoint, SeriesError>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Marketstack { records, exchange } => {
                for rec in records.by_ref() {
                    if let Some(ex) = exchange.as_deref()
                        && rec.value.exchange != ex
                    {
                        continue;
                    }
                    let Some(close) = rec.value.close else {
                        continue;
                    };
                    let date = rec.value.date.date_naive();
                    return Some(close.to_finite_f64().map(|v| SeriesPoint::new(date, v)));
                }
                None
            }
            Self::Coinmarketcap {
                records,
                convert,
                asset_id,
            } => {
                for rec in records.by_ref() {
                    if let Some(id) = *asset_id
                        && rec.value.id != id
                    {
                        continue;
                    }
                    let Some(quote) = rec.value.quote.get(convert) else {
                        continue;
                    };
                    let Some(price) = quote.price else {
                        continue;
                    };
                    let ts = quote
                        .last_updated
                        .or(rec.value.last_updated)
                        .unwrap_or(rec.fetched_at);
                    let date = ts.date_naive();
                    return Some(price.to_finite_f64().map(|v| SeriesPoint::new(date, v)));
                }
                None
            }
            Self::Oxr {
                records,
                currency,
                target_base,
            } => {
                for rec in records.by_ref() {
                    let Some(dt) = DateTime::<Utc>::from_timestamp(rec.value.timestamp, 0) else {
                        continue;
                    };
                    let date = dt.date_naive();
                    if let Some(point) =
                        oxr_price_in_base(&rec.value, currency, target_base, date).transpose()
                    {
                        return Some(point);
                    }
                }
                None
            }
            Self::Xetra { records } => records.next().map(|rec| {
                let date = rec.value.date;
                rec.value
                    .close
                    .to_finite_f64()
                    .map(|v| SeriesPoint::new(date, v))
            }),
            Self::Investing { records } => {
                for rec in records.by_ref() {
                    let Some(price) = rec.value.price else {
                        continue;
                    };
                    let date = rec.value.date;
                    return Some(price.to_finite_f64().map(|v| SeriesPoint::new(date, v)));
                }
                None
            }
            Self::Manual { points } => points.next().map(Ok),
        }
    }
}

/// Concrete, unboxed iterator yielding chronological observations from any `dividend` or `split`
/// source provider.
pub(crate) enum EventSourceIter {
    Marketstack {
        records: vec::IntoIter<CachedRecord<MarketstackEodEntry>>,
        exchange: Option<String>,
        track: SeriesTrack,
    },
    Manual {
        points: vec::IntoIter<SeriesPoint>,
    },
}

impl Iterator for EventSourceIter {
    type Item = Result<SeriesPoint, SeriesError>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Marketstack {
                records,
                exchange,
                track,
            } => {
                for rec in records.by_ref() {
                    if let Some(ex) = exchange.as_deref()
                        && rec.value.exchange != ex
                    {
                        continue;
                    }
                    let raw = match *track {
                        SeriesTrack::Dividend => rec.value.dividend,
                        SeriesTrack::Split => rec.value.split_factor,
                        SeriesTrack::Day | SeriesTrack::Adjustment => None,
                    };
                    let Some(val) = raw else {
                        continue;
                    };
                    let date = rec.value.date.date_naive();
                    return Some(val.to_finite_f64().map(|v| SeriesPoint::new(date, v)));
                }
                None
            }
            Self::Manual { points } => points.next().map(Ok),
        }
    }
}

/// Streaming output of a single projected `day` source before composition.
pub(crate) struct DaySourceStream {
    /// Unboxed chronological raw price observations from the source.
    pub(crate) points: DaySourceIter,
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

/// Opens an unboxed `day` source iterator and its effective covered date intervals.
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
            Ok(DaySourceStream {
                points: DaySourceIter::Marketstack {
                    records: res.records.into_iter(),
                    exchange: exchange.clone(),
                },
                coverage,
            })
        }
        DaySourceKind::CoinmarketcapQuote {
            symbol: cmc_sym,
            convert,
            asset_id,
        } => {
            let ts_range = query_range.and_then(date_range_to_ts_range);
            let res = cache.coinmarketcap_quotes(cmc_sym, ts_range, as_of)?;
            let coverage = effective_coverage(&res.coverage, input, query_range);
            Ok(DaySourceStream {
                points: DaySourceIter::Coinmarketcap {
                    records: res.records.into_iter(),
                    convert: convert.clone(),
                    asset_id: *asset_id,
                },
                coverage,
            })
        }
        DaySourceKind::Oxr { currency, oxr_base } => {
            let res = cache.oxr_rates(oxr_base, query_range, as_of)?;
            let coverage = effective_coverage(&res.coverage, input, query_range);
            Ok(DaySourceStream {
                points: DaySourceIter::Oxr {
                    records: res.records.into_iter(),
                    currency: currency.clone(),
                    target_base: symbol.base.clone(),
                },
                coverage,
            })
        }
        DaySourceKind::Xetra { source_key } => {
            let res = cache.xetra_entries(source_key, query_range, as_of)?;
            let coverage = effective_coverage(&res.coverage, input, query_range);
            Ok(DaySourceStream {
                points: DaySourceIter::Xetra {
                    records: res.records.into_iter(),
                },
                coverage,
            })
        }
        DaySourceKind::Investing { source_key } => {
            let res = cache.investing_entries(source_key, query_range, as_of)?;
            let coverage = effective_coverage(&res.coverage, input, query_range);
            Ok(DaySourceStream {
                points: DaySourceIter::Investing {
                    records: res.records.into_iter(),
                },
                coverage,
            })
        }
        DaySourceKind::Manual { points } => Ok(DaySourceStream {
            points: DaySourceIter::Manual {
                points: sorted_manual_points(points),
            },
            coverage: Vec::new(),
        }),
    }
}

/// Opens an unboxed sparse event (`dividend` or `split`) source iterator.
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
) -> Result<EventSourceIter, SeriesError> {
    match source {
        EventSourceKind::MarketstackEod { symbol, exchange } => {
            let res = cache.marketstack_eod(symbol, query_range, as_of)?;
            Ok(EventSourceIter::Marketstack {
                records: res.records.into_iter(),
                exchange: exchange.clone(),
                track,
            })
        }
        EventSourceKind::Manual { points } => Ok(EventSourceIter::Manual {
            points: sorted_manual_points(points),
        }),
    }
}

fn sorted_manual_points(points: &[ManualPointConfig]) -> vec::IntoIter<SeriesPoint> {
    let mut sorted: Vec<SeriesPoint> = points
        .iter()
        .map(|p| SeriesPoint::new(p.date, p.value))
        .collect();
    if !sorted.is_sorted_by_key(|p| p.date) {
        sorted.sort_by_key(|p| p.date);
    }
    sorted.into_iter()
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
