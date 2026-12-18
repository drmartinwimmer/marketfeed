mod coinmarketcap;
mod marketstack;
mod marketstack_history;
mod oxr;

use crate::clock::{CacheClock, SystemClock};
use crate::config::{CacheConfig, ScheduleRule};
use crate::error::CacheError;
use crate::store::{
    CoverageDepth, NewCoverageSpan, NewFetchRecord, SqliteStore, StoredCoverageSpan, TimestampCodec,
};
use crate::throttle::ThrottleBlock;
use crate::traits::MarketfeedCache;
use crate::types::{
    CacheGap, CachePolicy, CacheResult, CachedRecord, CoinmarketcapCacheQuery, CoverageSpan,
    CsvCacheQuery, DateRange, FetchOutcome, FetchRecord, FreshnessStatus, GapReason,
    ImportMetadata, ImportReport, MarketstackCacheQuery, ObservationVersion, OxrCacheQuery,
    OxrEndpointKind, ProviderKind, RecordOrigin, SpanNormalizer, TimeSpan, TimestampRange,
};
use crate::upstream::{CoinmarketcapUpstream, MarketstackUpstream, OxrUpstream};
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed::coinmarketcap::CoinmarketcapAssetQuote;
use marketfeed::investing::InvestingEntry;
use marketfeed::marketstack::MarketstackEodEntry;
use marketfeed::oxr::OxrRates;
use marketfeed::xetra::XetraEntry;
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

/// Local SQLite-backed implementation of [`MarketfeedCache`].
pub struct SqliteCache<C: CacheClock = SystemClock> {
    pub(super) store: SqliteStore,
    pub(super) config: CacheConfig,
    pub(super) clock: C,
    pub(super) marketstack: Option<Box<dyn MarketstackUpstream>>,
    pub(super) coinmarketcap: Option<Box<dyn CoinmarketcapUpstream>>,
    pub(super) oxr: Option<Box<dyn OxrUpstream>>,
}

impl<C: CacheClock> fmt::Debug for SqliteCache<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqliteCache")
            .field("config", &self.config)
            .field("has_marketstack", &self.marketstack.is_some())
            .field("has_coinmarketcap", &self.coinmarketcap.is_some())
            .field("has_oxr", &self.oxr.is_some())
            .finish_non_exhaustive()
    }
}

impl SqliteCache<SystemClock> {
    /// Opens or creates a persistent SQLite cache at `path` using [`SystemClock`].
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] if `config` is invalid, the database cannot be opened or migrated,
    /// or the database schema version is newer than supported.
    pub fn open(path: &Path, config: CacheConfig) -> Result<Self, CacheError> {
        Self::open_with_clock(path, config, SystemClock)
    }

    /// Opens an in-memory SQLite cache using [`SystemClock`].
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] if `config` is invalid or SQLite initialization fails.
    pub fn open_in_memory(config: CacheConfig) -> Result<Self, CacheError> {
        Self::open_in_memory_with_clock(config, SystemClock)
    }
}

impl<C: CacheClock> SqliteCache<C> {
    /// Opens or creates a persistent SQLite cache at `path` with a custom [`CacheClock`].
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] if `config` is invalid or SQLite open/migration fails.
    pub fn open_with_clock(path: &Path, config: CacheConfig, clock: C) -> Result<Self, CacheError> {
        config.validate()?;
        let store = SqliteStore::open(path, config.storage)?;
        Ok(Self {
            store,
            config,
            clock,
            marketstack: None,
            coinmarketcap: None,
            oxr: None,
        })
    }

    /// Opens an in-memory SQLite cache with a custom [`CacheClock`].
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] if `config` is invalid or SQLite initialization fails.
    pub fn open_in_memory_with_clock(config: CacheConfig, clock: C) -> Result<Self, CacheError> {
        config.validate()?;
        let store = SqliteStore::open_in_memory(config.storage)?;
        Ok(Self {
            store,
            config,
            clock,
            marketstack: None,
            coinmarketcap: None,
            oxr: None,
        })
    }

    /// Attaches an upstream Marketstack client.
    #[must_use]
    pub fn with_marketstack<U: MarketstackUpstream + 'static>(mut self, client: U) -> Self {
        self.marketstack = Some(Box::new(client));
        self
    }

    /// Attaches an upstream CoinMarketCap client.
    #[must_use]
    pub fn with_coinmarketcap<U: CoinmarketcapUpstream + 'static>(mut self, client: U) -> Self {
        self.coinmarketcap = Some(Box::new(client));
        self
    }

    /// Attaches an upstream OpenExchangeRates client.
    #[must_use]
    pub fn with_oxr<U: OxrUpstream + 'static>(mut self, client: U) -> Self {
        self.oxr = Some(Box::new(client));
        self
    }

    /// Returns a reference to the active [`CacheConfig`].
    #[must_use]
    pub const fn config(&self) -> &CacheConfig {
        &self.config
    }

    pub(super) fn validate_date_bounds(
        date_from: Option<NaiveDate>,
        date_to: Option<NaiveDate>,
    ) -> Result<(), CacheError> {
        if let (Some(start), Some(end)) = (date_from, date_to) {
            let _ = DateRange::new(start, end)?;
        }
        Ok(())
    }

    pub(super) fn validate_timestamp_bounds(
        from: Option<DateTime<Utc>>,
        to: Option<DateTime<Utc>>,
    ) -> Result<(), CacheError> {
        if let (Some(start), Some(end)) = (from, to) {
            let _ = TimestampRange::new(start, end)?;
        }
        Ok(())
    }

    pub(super) fn handle_throttle_block(
        policy: CachePolicy,
        provider: ProviderKind,
        block: ThrottleBlock,
        scope: String,
        span: TimeSpan,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<(), CacheError> {
        match policy {
            CachePolicy::StaleOnThrottle => {
                gaps.push(CacheGap {
                    scope,
                    span,
                    reason: block.into_gap_reason(),
                });
                Ok(())
            }
            CachePolicy::CacheOrFetch | CachePolicy::ForceRefresh => {
                Err(block.into_error(provider))
            }
            CachePolicy::CacheOnly => {
                gaps.push(CacheGap {
                    scope,
                    span,
                    reason: GapReason::Offline,
                });
                Ok(())
            }
        }
    }

    pub(super) fn build_date_coverage_spans(
        stored: &[StoredCoverageSpan],
        now: DateTime<Utc>,
        recent_cutoff: Option<NaiveDate>,
        tail_rule: Option<&ScheduleRule>,
    ) -> Result<Vec<CoverageSpan>, CacheError> {
        let mut spans = Vec::with_capacity(stored.len());
        for row in stored {
            let start = TimestampCodec::parse_date(&row.range_start, "range_start")?;
            let end = TimestampCodec::parse_date(&row.range_end, "range_end")?;
            let range = DateRange::new(start, end)?;
            let freshness = match (recent_cutoff, tail_rule) {
                (Some(cutoff), Some(rule)) if end >= cutoff => {
                    rule.evaluate_freshness(row.fetched_at, now)?
                }
                _ => FreshnessStatus::Fresh,
            };
            spans.push(CoverageSpan {
                scope: row.scope_key.clone(),
                span: TimeSpan::Dates(range),
                fetched_at: row.fetched_at,
                freshness,
            });
        }
        Ok(SpanNormalizer::normalize_coverage(spans))
    }

    pub(super) fn covered_date_ranges(
        stored: &[StoredCoverageSpan],
    ) -> Result<Vec<DateRange>, CacheError> {
        let mut ranges = Vec::with_capacity(stored.len());
        for row in stored {
            let start = TimestampCodec::parse_date(&row.range_start, "range_start")?;
            let end = TimestampCodec::parse_date(&row.range_end, "range_end")?;
            ranges.push(DateRange::new(start, end)?);
        }
        Ok(ranges)
    }

    fn query_csv_provider<T, F>(
        &self,
        provider: ProviderKind,
        query: &CsvCacheQuery,
        fetch_records: F,
    ) -> Result<CacheResult<T>, CacheError>
    where
        F: FnOnce() -> Result<Vec<CachedRecord<T>>, CacheError>,
    {
        if query.source_key.trim().is_empty() {
            return Err(CacheError::InvalidQuery {
                message: "source_key must not be empty".to_string(),
            });
        }
        Self::validate_date_bounds(query.date_from, query.date_to)?;

        let records = fetch_records()?;
        let stored_spans = self
            .store
            .coverage_spans(provider, &query.source_key, query.as_of)?;
        let now = query.as_of.unwrap_or_else(|| self.clock.now());
        let coverage = Self::build_date_coverage_spans(&stored_spans, now, None, None)?;

        let mut gaps = Vec::new();
        if let (Some(start), Some(end)) = (query.date_from, query.date_to) {
            let requested = DateRange::new(start, end)?;
            let covered = Self::covered_date_ranges(&stored_spans)?;
            for missing in SpanNormalizer::uncovered_date_ranges(requested, covered) {
                gaps.push(CacheGap {
                    scope: query.source_key.clone(),
                    span: TimeSpan::Dates(missing),
                    reason: GapReason::Offline,
                });
            }
        }

        Ok(CacheResult {
            records,
            coverage,
            gaps: SpanNormalizer::normalize_gaps(gaps),
        })
    }
}

impl<C: CacheClock> MarketfeedCache for SqliteCache<C> {
    fn marketstack_eod(
        &mut self,
        query: &MarketstackCacheQuery,
    ) -> Result<CacheResult<MarketstackEodEntry>, CacheError> {
        self.execute_marketstack_query(query)
    }

    fn coinmarketcap_quotes(
        &mut self,
        query: &CoinmarketcapCacheQuery,
    ) -> Result<CacheResult<CoinmarketcapAssetQuote>, CacheError> {
        self.execute_coinmarketcap_query(query)
    }

    fn oxr_rates(&mut self, query: &OxrCacheQuery) -> Result<CacheResult<OxrRates>, CacheError> {
        self.execute_oxr_query(query)
    }

    fn xetra_entries(&self, query: &CsvCacheQuery) -> Result<CacheResult<XetraEntry>, CacheError> {
        self.query_csv_provider(ProviderKind::Xetra, query, || {
            self.store.query_xetra(
                &query.source_key,
                query.date_from,
                query.date_to,
                query.as_of,
            )
        })
    }

    fn investing_entries(
        &self,
        query: &CsvCacheQuery,
    ) -> Result<CacheResult<InvestingEntry>, CacheError> {
        self.query_csv_provider(ProviderKind::Investing, query, || {
            self.store.query_investing(
                &query.source_key,
                query.date_from,
                query.date_to,
                query.as_of,
            )
        })
    }

    fn import_marketstack_eod(
        &mut self,
        entries: &[MarketstackEodEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        let mut bounds: BTreeMap<String, (NaiveDate, NaiveDate)> = BTreeMap::new();
        for entry in entries {
            let d = entry.date.date_naive();
            bounds
                .entry(entry.symbol.clone())
                .and_modify(|(min_d, max_d)| {
                    *min_d = (*min_d).min(d);
                    *max_d = (*max_d).max(d);
                })
                .or_insert((d, d));
        }

        let coverage: Vec<NewCoverageSpan> = bounds
            .into_iter()
            .map(|(symbol, (start, end))| NewCoverageSpan {
                scope_key: symbol,
                range_start: TimestampCodec::format_date(start),
                range_end: TimestampCodec::format_date(end),
                depth: CoverageDepth::Partial,
            })
            .collect();

        let fetch = NewFetchRecord {
            provider: ProviderKind::Marketstack,
            endpoint: "import".to_string(),
            origin: RecordOrigin::Import,
            fetched_at: metadata.recorded_at,
            request_json: serde_json::json!({ "count": entries.len() }).to_string(),
            outcome: FetchOutcome::Success,
            error_message: None,
            cost_units: 0,
            row_count: u64::try_from(entries.len()).unwrap_or(u64::MAX),
            provenance: metadata.provenance.clone(),
        };

        self.store
            .record_marketstack_batch(&fetch, entries, &coverage)
    }

    fn import_coinmarketcap_quotes(
        &mut self,
        quotes: &[CoinmarketcapAssetQuote],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        let mut bounds: BTreeMap<String, (DateTime<Utc>, DateTime<Utc>)> = BTreeMap::new();
        for quote in quotes {
            let ts = quote.last_updated.unwrap_or(metadata.recorded_at);
            bounds
                .entry(quote.symbol.clone())
                .and_modify(|(min_t, max_t)| {
                    *min_t = (*min_t).min(ts);
                    *max_t = (*max_t).max(ts);
                })
                .or_insert((ts, ts));
        }

        let coverage: Vec<NewCoverageSpan> = bounds
            .into_iter()
            .map(|(symbol, (start, end))| NewCoverageSpan {
                scope_key: symbol,
                range_start: TimestampCodec::format_utc(start),
                range_end: TimestampCodec::format_utc(end),
                depth: CoverageDepth::Partial,
            })
            .collect();

        let fetch = NewFetchRecord {
            provider: ProviderKind::Coinmarketcap,
            endpoint: "import".to_string(),
            origin: RecordOrigin::Import,
            fetched_at: metadata.recorded_at,
            request_json: serde_json::json!({ "count": quotes.len() }).to_string(),
            outcome: FetchOutcome::Success,
            error_message: None,
            cost_units: 0,
            row_count: u64::try_from(quotes.len()).unwrap_or(u64::MAX),
            provenance: metadata.provenance.clone(),
        };

        self.store
            .record_coinmarketcap_batch(&fetch, quotes, metadata.recorded_at, &coverage)
    }

    fn import_oxr_rates(
        &mut self,
        endpoint_kind: OxrEndpointKind,
        rates: &[OxrRates],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        let mut pairs = Vec::with_capacity(rates.len());
        let mut coverage = Vec::with_capacity(rates.len());

        for sheet in rates {
            let obs_dt = DateTime::from_timestamp(sheet.timestamp, 0).ok_or_else(|| {
                CacheError::InvalidQuery {
                    message: format!("invalid OXR Unix timestamp {}", sheet.timestamp),
                }
            })?;
            let date_str = TimestampCodec::format_date(obs_dt.date_naive());
            coverage.push(NewCoverageSpan {
                scope_key: Self::oxr_scope_key(&sheet.base, endpoint_kind),
                range_start: date_str.clone(),
                range_end: date_str,
                depth: CoverageDepth::Partial,
            });
            pairs.push((endpoint_kind, sheet.clone()));
        }

        let fetch = NewFetchRecord {
            provider: ProviderKind::Oxr,
            endpoint: format!("import_{}", endpoint_kind.as_str()),
            origin: RecordOrigin::Import,
            fetched_at: metadata.recorded_at,
            request_json: serde_json::json!({
                "endpoint_kind": endpoint_kind,
                "count": rates.len(),
            })
            .to_string(),
            outcome: FetchOutcome::Success,
            error_message: None,
            cost_units: 0,
            row_count: u64::try_from(rates.len()).unwrap_or(u64::MAX),
            provenance: metadata.provenance.clone(),
        };

        self.store.record_oxr_batch(&fetch, &pairs, &coverage)
    }

    fn import_xetra(
        &mut self,
        source_key: &str,
        entries: &[XetraEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        if source_key.trim().is_empty() {
            return Err(CacheError::InvalidQuery {
                message: "source_key must not be empty".to_string(),
            });
        }
        self.store.import_xetra(source_key, entries, metadata)
    }

    fn import_investing(
        &mut self,
        source_key: &str,
        entries: &[InvestingEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        if source_key.trim().is_empty() {
            return Err(CacheError::InvalidQuery {
                message: "source_key must not be empty".to_string(),
            });
        }
        self.store.import_investing(source_key, entries, metadata)
    }

    fn list_fetches(
        &self,
        provider: Option<ProviderKind>,
        limit: Option<u32>,
    ) -> Result<Vec<FetchRecord>, CacheError> {
        self.store.list_fetches(provider, limit)
    }

    fn marketstack_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError> {
        self.store.marketstack_observations_for_fetch(fetch_id)
    }

    fn marketstack_observation_history(
        &self,
        symbol: &str,
        exchange: Option<&str>,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError> {
        self.store
            .marketstack_observation_history(symbol, exchange, date)
    }

    fn coinmarketcap_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<CoinmarketcapAssetQuote>>, CacheError> {
        self.store.coinmarketcap_observations_for_fetch(fetch_id)
    }

    fn oxr_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<OxrRates>>, CacheError> {
        self.store.oxr_observations_for_fetch(fetch_id)
    }

    fn xetra_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<XetraEntry>>, CacheError> {
        self.store.xetra_observations_for_fetch(fetch_id)
    }

    fn investing_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<InvestingEntry>>, CacheError> {
        self.store.investing_observations_for_fetch(fetch_id)
    }
}
