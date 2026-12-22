use crate::coinmarketcap::{CoinmarketcapStore, CoinmarketcapUpstream};
use crate::config::CacheConfig;
use crate::csv_sources::CsvStore;
use crate::db::SqliteDb;
use crate::error::CacheError;
use crate::marketstack::{MarketstackStore, MarketstackUpstream};
use crate::model::{
    CacheResult, DateRange, FetchRecord, ImportMetadata, ImportReport, ObservationVersion,
    OxrEndpointKind, ProviderKind, RefreshMode, TimestampRange, UpdateReport,
};
use crate::oxr::{OxrStore, OxrUpstream};
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed::coinmarketcap::CoinmarketcapAssetQuote;
use marketfeed::investing::InvestingEntry;
use marketfeed::marketstack::MarketstackEodEntry;
use marketfeed::oxr::OxrRates;
use marketfeed::xetra::XetraEntry;
use std::path::Path;

/// Concise backend-agnostic read interface implemented by [`SqliteCache`] and future remote HTTP
/// clients targeting `marketfeed-server`.
///
/// Read operations never perform live upstream fetches or mutate cache state.
pub trait MarketfeedCache {
    /// Queries cached Marketstack EOD records for `symbol`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input or storage/decoding failures.
    fn marketstack_eod(
        &self,
        symbol: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<MarketstackEodEntry>, CacheError>;

    /// Queries cached CoinMarketCap quote snapshots for `symbol`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input or storage/decoding failures.
    fn coinmarketcap_quotes(
        &self,
        symbol: &str,
        range: Option<TimestampRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<CoinmarketcapAssetQuote>, CacheError>;

    /// Queries cached OpenExchangeRates snapshots for `base` currency.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input or storage/decoding failures.
    fn oxr_rates(
        &self,
        base: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<OxrRates>, CacheError>;

    /// Queries imported Deutsche Börse / Xetra records for `source_key`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input or storage/decoding failures.
    fn xetra_entries(
        &self,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<XetraEntry>, CacheError>;

    /// Queries imported Investing.com records for `source_key`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input or storage/decoding failures.
    fn investing_entries(
        &self,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<InvestingEntry>, CacheError>;
}

/// Local embedded SQLite cache separating read-only queries from explicit provider updates and
/// generic imports.
#[derive(Debug)]
pub struct SqliteCache {
    db: SqliteDb,
    config: CacheConfig,
}

impl SqliteCache {
    /// Opens or creates a persistent WAL-mode SQLite cache at `path`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] if `config` is invalid, the database cannot be opened/migrated, or
    /// its schema version is newer than supported.
    pub fn open(path: &Path, config: CacheConfig) -> Result<Self, CacheError> {
        config.validate()?;
        let db = SqliteDb::open(path, config.storage)?;
        Ok(Self { db, config })
    }

    /// Opens an in-memory SQLite cache (useful for tests and ephemeral workloads).
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] if `config` is invalid or SQLite initialization fails.
    pub fn open_in_memory(config: CacheConfig) -> Result<Self, CacheError> {
        config.validate()?;
        let db = SqliteDb::open_in_memory(config.storage)?;
        Ok(Self { db, config })
    }

    /// Returns the active [`CacheConfig`].
    #[must_use]
    pub const fn config(&self) -> &CacheConfig {
        &self.config
    }

    /// Updates recent Marketstack EOD data for an explicit batch of `symbols` in a single
    /// `PageLimit::Pages(1)` request when stale, respecting throttling and persistent backoff.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input, SQLite failures, or upstream errors.
    pub fn update_marketstack_recent<U: MarketstackUpstream>(
        &mut self,
        client: &U,
        symbols: &[String],
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<UpdateReport, CacheError> {
        MarketstackStore::update_recent(
            &mut self.db,
            &self.config.marketstack,
            client,
            symbols,
            mode,
            now,
        )
    }

    /// Backfills an uncovered historical `range` (or performs a full-history reload when `range`
    /// is `None`, guarded by `history_min_remaining_quota`) for `symbol`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input, SQLite failures, or upstream errors.
    pub fn update_marketstack_history<U: MarketstackUpstream>(
        &mut self,
        client: &U,
        symbol: &str,
        range: Option<DateRange>,
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<UpdateReport, CacheError> {
        MarketstackStore::update_history(
            &mut self.db,
            &self.config.marketstack,
            client,
            symbol,
            range,
            mode,
            now,
        )
    }

    /// Fetches a fresh CoinMarketCap `/v2/cryptocurrency/quotes/latest` snapshot batch for any
    /// stale `symbols`, billing actual `status.credit_count`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input, SQLite failures, or upstream errors.
    pub fn update_coinmarketcap<U: CoinmarketcapUpstream>(
        &mut self,
        client: &U,
        symbols: &[String],
        convert: &[String],
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<UpdateReport, CacheError> {
        CoinmarketcapStore::update_latest(
            &mut self.db,
            &self.config.coinmarketcap,
            client,
            symbols,
            convert,
            mode,
            now,
        )
    }

    /// Fetches an unfiltered OpenExchangeRates `/api/latest.json` sheet (including alternative
    /// currencies) for `base` when stale.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input, SQLite failures, or upstream errors.
    pub fn update_oxr_latest<U: OxrUpstream>(
        &mut self,
        client: &U,
        base: &str,
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<UpdateReport, CacheError> {
        OxrStore::update_latest(&mut self.db, &self.config.oxr, client, base, mode, now)
    }

    /// Fetches uncovered closed past dates in `range` from OpenExchangeRates
    /// `/api/historical/{date}.json` (unfiltered full sheet including alternative currencies).
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input, SQLite failures, or upstream errors.
    pub fn update_oxr_historical<U: OxrUpstream>(
        &mut self,
        client: &U,
        base: &str,
        range: DateRange,
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<UpdateReport, CacheError> {
        OxrStore::update_historical(
            &mut self.db,
            &self.config.oxr,
            client,
            base,
            range,
            mode,
            now,
        )
    }

    /// Queries Marketstack EOD records evaluating freshness against an explicit `now` timestamp.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input or storage failures.
    pub fn marketstack_eod_at(
        &self,
        symbol: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Result<CacheResult<MarketstackEodEntry>, CacheError> {
        MarketstackStore::query(
            &self.db,
            &self.config.marketstack,
            symbol,
            range,
            as_of,
            now,
        )
    }

    /// Queries CoinMarketCap snapshots evaluating freshness against an explicit `now` timestamp.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input or storage failures.
    pub fn coinmarketcap_quotes_at(
        &self,
        symbol: &str,
        range: Option<TimestampRange>,
        as_of: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Result<CacheResult<CoinmarketcapAssetQuote>, CacheError> {
        CoinmarketcapStore::query(
            &self.db,
            &self.config.coinmarketcap,
            symbol,
            range,
            as_of,
            now,
        )
    }

    /// Queries OpenExchangeRates snapshots evaluating freshness against an explicit `now`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input or storage failures.
    pub fn oxr_rates_at(
        &self,
        base: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Result<CacheResult<OxrRates>, CacheError> {
        OxrStore::query(&self.db, &self.config.oxr, base, range, as_of, now)
    }

    /// Imports pre-existing Marketstack EOD entries idempotently with zero quota cost.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on serialization or SQLite failures.
    pub fn import_marketstack_eod(
        &mut self,
        entries: &[MarketstackEodEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        MarketstackStore::import(&mut self.db, entries, metadata)
    }

    /// Imports pre-existing CoinMarketCap quotes idempotently with zero quota cost.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on serialization or SQLite failures.
    pub fn import_coinmarketcap_quotes(
        &mut self,
        quotes: &[CoinmarketcapAssetQuote],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        CoinmarketcapStore::import(&mut self.db, quotes, metadata)
    }

    /// Imports pre-existing OpenExchangeRates snapshots idempotently with zero quota cost.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid timestamps, serialization, or SQLite failures.
    pub fn import_oxr_rates(
        &mut self,
        endpoint_kind: OxrEndpointKind,
        rates: &[OxrRates],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        OxrStore::import(&mut self.db, endpoint_kind, rates, metadata)
    }

    /// Imports Xetra CSV entries under an opaque `source_key`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid key, serialization, or SQLite failures.
    pub fn import_xetra(
        &mut self,
        source_key: &str,
        entries: &[XetraEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        CsvStore::import_xetra(&mut self.db, source_key, entries, metadata)
    }

    /// Imports Investing.com CSV entries under an opaque `source_key`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid key, serialization, or SQLite failures.
    pub fn import_investing(
        &mut self,
        source_key: &str,
        entries: &[InvestingEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        CsvStore::import_investing(&mut self.db, source_key, entries, metadata)
    }

    /// Lists immutable fetch and import audit records, newest first.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on SQLite or decoding failures.
    pub fn list_fetches(
        &self,
        provider: Option<ProviderKind>,
        limit: Option<u32>,
    ) -> Result<Vec<FetchRecord>, CacheError> {
        self.db.list_fetches(provider, limit)
    }

    /// Lists all Marketstack observations linked to `fetch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on SQLite or decoding failures.
    pub fn marketstack_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError> {
        MarketstackStore::observations_for_fetch(&self.db, fetch_id)
    }

    /// Lists the full bitemporal version history for a Marketstack `(symbol, date)`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on SQLite or decoding failures.
    pub fn marketstack_observation_history(
        &self,
        symbol: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError> {
        MarketstackStore::observation_history(&self.db, symbol, date)
    }

    /// Lists all CoinMarketCap observations linked to `fetch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on SQLite or decoding failures.
    pub fn coinmarketcap_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<CoinmarketcapAssetQuote>>, CacheError> {
        CoinmarketcapStore::observations_for_fetch(&self.db, fetch_id)
    }

    /// Lists all OpenExchangeRates observations linked to `fetch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on SQLite or decoding failures.
    pub fn oxr_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<OxrRates>>, CacheError> {
        OxrStore::observations_for_fetch(&self.db, fetch_id)
    }

    /// Lists all Xetra observations linked to `fetch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on SQLite or decoding failures.
    pub fn xetra_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<XetraEntry>>, CacheError> {
        CsvStore::xetra_observations_for_fetch(&self.db, fetch_id)
    }

    /// Lists all Investing.com observations linked to `fetch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on SQLite or decoding failures.
    pub fn investing_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<InvestingEntry>>, CacheError> {
        CsvStore::investing_observations_for_fetch(&self.db, fetch_id)
    }
}

impl MarketfeedCache for SqliteCache {
    fn marketstack_eod(
        &self,
        symbol: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<MarketstackEodEntry>, CacheError> {
        self.marketstack_eod_at(symbol, range, as_of, Utc::now())
    }

    fn coinmarketcap_quotes(
        &self,
        symbol: &str,
        range: Option<TimestampRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<CoinmarketcapAssetQuote>, CacheError> {
        self.coinmarketcap_quotes_at(symbol, range, as_of, Utc::now())
    }

    fn oxr_rates(
        &self,
        base: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<OxrRates>, CacheError> {
        self.oxr_rates_at(base, range, as_of, Utc::now())
    }

    fn xetra_entries(
        &self,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<XetraEntry>, CacheError> {
        CsvStore::query_xetra(&self.db, source_key, range, as_of)
    }

    fn investing_entries(
        &self,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<InvestingEntry>, CacheError> {
        CsvStore::query_investing(&self.db, source_key, range, as_of)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BackoffStrategy;
    use crate::model::{FetchOutcome, UpdateStatus};
    use chrono::{Duration, TimeZone};
    use googletest::prelude::*;
    use marketfeed::marketstack::{
        MarketstackEodFetch, MarketstackEodRequest, MarketstackError, PaginationCompletion,
    };
    use rust_decimal::Decimal;
    use tempfile::TempDir;

    struct FailingMarketstack;

    impl MarketstackUpstream for FailingMarketstack {
        fn eod_with_stats(
            &self,
            _request: &MarketstackEodRequest,
        ) -> Result<MarketstackEodFetch, MarketstackError> {
            Err(MarketstackError::UnexpectedStatus {
                status: 429,
                body: "rate limited".to_string(),
            })
        }
    }

    struct SucceedingMarketstack {
        entry: MarketstackEodEntry,
    }

    impl MarketstackUpstream for SucceedingMarketstack {
        fn eod_with_stats(
            &self,
            _request: &MarketstackEodRequest,
        ) -> Result<MarketstackEodFetch, MarketstackError> {
            Ok(MarketstackEodFetch {
                entries: vec![self.entry.clone()],
                requests_sent: 1,
                completion: PaginationCompletion::Complete,
            })
        }
    }

    fn read_via_trait<C: MarketfeedCache>(
        cache: &C,
        symbol: &str,
    ) -> Result<CacheResult<MarketstackEodEntry>, CacheError> {
        cache.marketstack_eod(symbol, None, None)
    }

    #[googletest::test]
    fn persist_failure_backoff_across_reopens_and_serve_read_trait()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let db_path = dir.path().join("cache.sqlite");
        let t0 = Utc
            .with_ymd_and_hms(2025, 4, 8, 12, 0, 0)
            .single()
            .ok_or("t0")?;
        let d1 = NaiveDate::from_ymd_opt(2025, 4, 7).ok_or("d1")?;
        let entry = MarketstackEodEntry {
            date: d1
                .and_hms_opt(0, 0, 0)
                .map(|n| Utc.from_utc_datetime(&n))
                .ok_or("dt")?,
            open: Some(Decimal::from(190)),
            adj_open: Some(Decimal::from(190)),
            close: Some(Decimal::from(195)),
            adj_close: Some(Decimal::from(195)),
            high: Some(Decimal::from(196)),
            adj_high: Some(Decimal::from(196)),
            low: Some(Decimal::from(189)),
            adj_low: Some(Decimal::from(189)),
            volume: Some(Decimal::from(100_000)),
            adj_volume: Some(Decimal::from(100_000)),
            split_factor: Some(Decimal::from(1)),
            dividend: Some(Decimal::from(0)),
            name: Some("Apple".to_string()),
            symbol: "AAPL".to_string(),
            exchange: "XNAS".to_string(),
            exchange_code: Some("NASDAQ".to_string()),
            asset_type: Some("Stock".to_string()),
            price_currency: Some("USD".to_string()),
        };

        let mut cfg = CacheConfig::default();
        cfg.marketstack.backoff = BackoffStrategy::FixedSeconds { seconds: 120 };

        {
            let mut cache = SqliteCache::open(&db_path, cfg.clone())?;
            assert_that!(
                cache.update_marketstack_recent(
                    &FailingMarketstack,
                    &["AAPL".to_string()],
                    RefreshMode::IfStale,
                    t0
                ),
                err(pat!(CacheError::Marketstack(_)))
            );
            let fetches = cache.list_fetches(Some(ProviderKind::Marketstack), None)?;
            let failed = fetches.first().ok_or("missing failed fetch")?;
            assert_that!(failed.outcome, eq(FetchOutcome::RateLimited));
        }

        {
            let mut cache = SqliteCache::open(&db_path, cfg)?;
            let upstream = SucceedingMarketstack { entry };

            // Still inside 120s backoff -> returns BackoffActive without calling upstream.
            let blocked = cache.update_marketstack_recent(
                &upstream,
                &["AAPL".to_string()],
                RefreshMode::IfStale,
                t0 + Duration::seconds(60),
            )?;
            assert_that!(blocked.status, pat!(UpdateStatus::BackoffActive { .. }));

            // Once backoff elapses -> succeeds and serves via MarketfeedCache trait.
            let updated = cache.update_marketstack_recent(
                &upstream,
                &["AAPL".to_string()],
                RefreshMode::IfStale,
                t0 + Duration::seconds(120),
            )?;
            assert_that!(updated.status, eq(UpdateStatus::Updated));

            let res = read_via_trait(&cache, "AAPL")?;
            assert_that!(res.records.len(), eq(1));

            let encoded = serde_json::to_string(&res)?;
            let decoded: CacheResult<MarketstackEodEntry> = serde_json::from_str(&encoded)?;
            assert_that!(&decoded, eq(&res));
        }
        Ok(())
    }
}
