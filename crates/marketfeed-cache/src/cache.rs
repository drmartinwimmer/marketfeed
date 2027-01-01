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
use crate::traits::MarketfeedCache;
use chrono::{DateTime, NaiveDate, Utc};
use directories::ProjectDirs;
use marketfeed::coinmarketcap::CoinmarketcapAssetQuote;
use marketfeed::investing::InvestingEntry;
use marketfeed::marketstack::MarketstackEodEntry;
use marketfeed::oxr::OxrRates;
use marketfeed::xetra::XetraEntry;
use std::path::{Path, PathBuf};

/// Local embedded SQLite cache separating read-only queries from explicit provider updates and
/// generic imports.
#[derive(Debug)]
pub struct SqliteCache {
    db: SqliteDb,
    config: CacheConfig,
}

impl SqliteCache {
    /// Standard SQLite cache database file name (`"cache.sqlite"`).
    pub const DEFAULT_FILE_NAME: &'static str = "cache.sqlite";

    /// Returns the default OS data file path (`<data_dir>/marketfeed/cache.sqlite`).
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::DefaultDirUnavailable`] if the user data directory cannot be
    /// determined.
    pub fn default_path() -> Result<PathBuf, CacheError> {
        let dirs =
            ProjectDirs::from("", "", "marketfeed").ok_or(CacheError::DefaultDirUnavailable)?;
        Ok(dirs.data_dir().join(Self::DEFAULT_FILE_NAME))
    }

    /// Opens or creates the persistent WAL-mode SQLite cache at the default OS data path
    /// (`<data_dir>/marketfeed/cache.sqlite`).
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] if the data directory cannot be determined, `config` is invalid, the
    /// database cannot be opened/migrated, or its schema version is newer than supported.
    pub fn open_default(config: CacheConfig) -> Result<Self, CacheError> {
        let path = Self::default_path()?;
        Self::open(&path, config)
    }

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

    /// Lists the full bitemporal version history for CoinMarketCap `(symbol, date)` (UTC date).
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input, SQLite, or decoding failures.
    pub fn coinmarketcap_observation_history(
        &self,
        symbol: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<CoinmarketcapAssetQuote>>, CacheError> {
        CoinmarketcapStore::observation_history(&self.db, symbol, date)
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

    /// Lists the full bitemporal version history for OpenExchangeRates `(base, date)`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input, SQLite, or decoding failures.
    pub fn oxr_observation_history(
        &self,
        base: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<OxrRates>>, CacheError> {
        OxrStore::observation_history(&self.db, base, date)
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

    /// Lists the full bitemporal version history for Xetra `(source_key, date)`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input, SQLite, or decoding failures.
    pub fn xetra_observation_history(
        &self,
        source_key: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<XetraEntry>>, CacheError> {
        CsvStore::xetra_observation_history(&self.db, source_key, date)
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

    /// Lists the full bitemporal version history for Investing.com `(source_key, date)`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input, SQLite, or decoding failures.
    pub fn investing_observation_history(
        &self,
        source_key: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<InvestingEntry>>, CacheError> {
        CsvStore::investing_observation_history(&self.db, source_key, date)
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
    use crate::protocol::{BatchCacheRequest, BatchCacheResponse};
    use crate::traits::{MarketfeedCacheAudit, MarketfeedCacheImport, PrefetchedCache};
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

    #[googletest::test]
    fn query_observation_history_supports_oxr_coinmarketcap_xetra_and_investing()
    -> Result<(), Box<dyn std::error::Error>> {
        use marketfeed::coinmarketcap::CoinmarketcapAssetQuote;
        use std::collections::BTreeMap;

        let mut cache = SqliteCache::open_in_memory(CacheConfig::default())?;
        let d1 = NaiveDate::from_ymd_opt(2025, 4, 4).ok_or("d1")?;
        let t1 = Utc
            .with_ymd_and_hms(2025, 4, 4, 12, 0, 0)
            .single()
            .ok_or("t1")?;
        let t2 = Utc
            .with_ymd_and_hms(2025, 4, 5, 12, 0, 0)
            .single()
            .ok_or("t2")?;

        // OXR two versions on the same date
        let oxr_v1 = OxrRates {
            disclaimer: "d".to_string(),
            license: "l".to_string(),
            timestamp: t1.timestamp(),
            base: "USD".to_string(),
            rates: BTreeMap::from([("EUR".to_string(), Decimal::new(91, 2))]),
        };
        let oxr_v2 = OxrRates {
            rates: BTreeMap::from([("EUR".to_string(), Decimal::new(92, 2))]),
            ..oxr_v1.clone()
        };
        let _ = cache.import_oxr_rates(
            OxrEndpointKind::Historical,
            &[oxr_v1],
            &ImportMetadata::new(t1),
        )?;
        let _ = cache.import_oxr_rates(
            OxrEndpointKind::Historical,
            &[oxr_v2],
            &ImportMetadata::new(t2),
        )?;
        let oxr_hist = cache.oxr_observation_history("USD", d1)?;
        assert_that!(oxr_hist.len(), eq(2));

        // CoinMarketCap history on UTC date
        let cmc_q = CoinmarketcapAssetQuote {
            id: 1,
            name: "Bitcoin".to_string(),
            symbol: "BTC".to_string(),
            slug: "bitcoin".to_string(),
            num_market_pairs: None,
            date_added: None,
            tags: Vec::new(),
            max_supply: None,
            circulating_supply: None,
            total_supply: None,
            is_active: None,
            infinite_supply: None,
            minted_market_cap: None,
            platform: None,
            cmc_rank: None,
            is_fiat: None,
            self_reported_circulating_supply: None,
            self_reported_market_cap: None,
            tvl_ratio: None,
            last_updated: Some(t1),
            quote: BTreeMap::new(),
        };
        let _ = cache.import_coinmarketcap_quotes(&[cmc_q], &ImportMetadata::new(t1))?;
        let cmc_hist = cache.coinmarketcap_observation_history("BTC", d1)?;
        assert_that!(cmc_hist.len(), eq(1));

        // Xetra & Investing history on date
        let xetra = XetraEntry {
            date: d1,
            open: Decimal::from(40),
            close: Decimal::from(41),
            high: Decimal::from(42),
            low: Decimal::from(39),
            volume: 100,
            volume_units: 10,
        };
        let _ = cache.import_xetra("enr", &[xetra], &ImportMetadata::new(t1))?;
        assert_that!(cache.xetra_observation_history("enr", d1)?.len(), eq(1));

        let inv = InvestingEntry {
            date: d1,
            price: Some(Decimal::from(150)),
            open: Some(Decimal::from(149)),
            high: Some(Decimal::from(151)),
            low: Some(Decimal::from(148)),
            volume: Some(Decimal::from(1000)),
            change_percent: None,
        };
        let _ = cache.import_investing("goog", &[inv], &ImportMetadata::new(t1))?;
        assert_that!(
            cache.investing_observation_history("goog", d1)?.len(),
            eq(1)
        );
        Ok(())
    }

    #[googletest::test]
    fn prefetch_cache_serves_batched_keys_without_requerying_inner()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::cell::Cell;
        use std::collections::BTreeSet;

        struct CountingCache {
            inner: SqliteCache,
            single_calls: Cell<usize>,
            batch_calls: Cell<usize>,
        }

        impl MarketfeedCache for CountingCache {
            fn marketstack_eod(
                &self,
                symbol: &str,
                range: Option<DateRange>,
                as_of: Option<DateTime<Utc>>,
            ) -> Result<CacheResult<MarketstackEodEntry>, CacheError> {
                self.single_calls.set(self.single_calls.get() + 1);
                self.inner.marketstack_eod(symbol, range, as_of)
            }

            fn coinmarketcap_quotes(
                &self,
                symbol: &str,
                range: Option<TimestampRange>,
                as_of: Option<DateTime<Utc>>,
            ) -> Result<CacheResult<CoinmarketcapAssetQuote>, CacheError> {
                self.single_calls.set(self.single_calls.get() + 1);
                self.inner.coinmarketcap_quotes(symbol, range, as_of)
            }

            fn oxr_rates(
                &self,
                base: &str,
                range: Option<DateRange>,
                as_of: Option<DateTime<Utc>>,
            ) -> Result<CacheResult<OxrRates>, CacheError> {
                self.single_calls.set(self.single_calls.get() + 1);
                self.inner.oxr_rates(base, range, as_of)
            }

            fn xetra_entries(
                &self,
                source_key: &str,
                range: Option<DateRange>,
                as_of: Option<DateTime<Utc>>,
            ) -> Result<CacheResult<XetraEntry>, CacheError> {
                self.single_calls.set(self.single_calls.get() + 1);
                self.inner.xetra_entries(source_key, range, as_of)
            }

            fn investing_entries(
                &self,
                source_key: &str,
                range: Option<DateRange>,
                as_of: Option<DateTime<Utc>>,
            ) -> Result<CacheResult<InvestingEntry>, CacheError> {
                self.single_calls.set(self.single_calls.get() + 1);
                self.inner.investing_entries(source_key, range, as_of)
            }

            fn batch_query(
                &self,
                request: &BatchCacheRequest,
            ) -> Result<BatchCacheResponse, CacheError> {
                self.batch_calls.set(self.batch_calls.get() + 1);
                self.inner.batch_query(request)
            }
        }

        let mut sqlite = SqliteCache::open_in_memory(CacheConfig::default())?;
        let d1 = NaiveDate::from_ymd_opt(2025, 4, 4).ok_or("d1")?;
        let t1 = Utc
            .with_ymd_and_hms(2025, 4, 4, 12, 0, 0)
            .single()
            .ok_or("t1")?;
        let xetra = XetraEntry {
            date: d1,
            open: Decimal::from(40),
            close: Decimal::from(41),
            high: Decimal::from(42),
            low: Decimal::from(39),
            volume: 100,
            volume_units: 10,
        };
        let import_report = MarketfeedCacheImport::import_xetra(
            &mut sqlite,
            "enr",
            &[xetra],
            &ImportMetadata::new(t1),
        )?;
        assert_that!(import_report.inserted_versions, eq(1));
        assert_that!(
            MarketfeedCacheAudit::list_fetches(&sqlite, Some(ProviderKind::Xetra), None)?.len(),
            eq(1)
        );

        let counting = CountingCache {
            inner: sqlite,
            single_calls: Cell::new(0),
            batch_calls: Cell::new(0),
        };
        let req = BatchCacheRequest {
            xetra_source_keys: BTreeSet::from(["enr".to_string()]),
            ..BatchCacheRequest::default()
        };
        let prefetched = PrefetchedCache::prefetch(&counting, &req)?;
        assert_that!(counting.batch_calls.get(), eq(1));
        assert_that!(counting.single_calls.get(), eq(0));

        // Repeated reads of the prefetched key hit memory without calling inner.
        let r1 = prefetched.xetra_entries("enr", None, None)?;
        let r2 = prefetched.xetra_entries("enr", None, None)?;
        assert_that!(r1.records.len(), eq(1));
        assert_that!(r2.records.len(), eq(1));
        assert_that!(counting.single_calls.get(), eq(0));

        // Unprefetched key falls back to inner.
        let _ = prefetched.xetra_entries("other", None, None)?;
        assert_that!(counting.single_calls.get(), eq(1));
        Ok(())
    }
}
