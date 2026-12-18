use crate::error::CacheError;
use crate::types::{
    CacheResult, CoinmarketcapCacheQuery, CsvCacheQuery, FetchRecord, ImportMetadata, ImportReport,
    MarketstackCacheQuery, ObservationVersion, OxrCacheQuery, OxrEndpointKind, ProviderKind,
};
use chrono::NaiveDate;
use marketfeed::coinmarketcap::CoinmarketcapAssetQuote;
use marketfeed::investing::InvestingEntry;
use marketfeed::marketstack::MarketstackEodEntry;
use marketfeed::oxr::OxrRates;
use marketfeed::xetra::XetraEntry;

/// Backend-agnostic cache interface implemented by local [`crate::SqliteCache`] and future remote
/// HTTP clients targeting `marketfeed-server`.
pub trait MarketfeedCache {
    /// Queries cached Marketstack EOD records (triggering upstream fetches per `query.policy`).
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid query bounds, SQLite failures, or strict-policy
    /// throttling/upstream errors.
    fn marketstack_eod(
        &mut self,
        query: &MarketstackCacheQuery,
    ) -> Result<CacheResult<MarketstackEodEntry>, CacheError>;

    /// Queries cached CoinMarketCap quote snapshots (triggering upstream fetches per
    /// `query.policy`).
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid query bounds, SQLite failures, or strict-policy
    /// throttling/upstream errors.
    fn coinmarketcap_quotes(
        &mut self,
        query: &CoinmarketcapCacheQuery,
    ) -> Result<CacheResult<CoinmarketcapAssetQuote>, CacheError>;

    /// Queries cached OpenExchangeRates snapshots (triggering upstream fetches per `query.policy`).
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid query bounds, SQLite failures, or strict-policy
    /// throttling/upstream errors.
    fn oxr_rates(&mut self, query: &OxrCacheQuery) -> Result<CacheResult<OxrRates>, CacheError>;

    /// Queries imported Deutsche Börse / Xetra records for `query.source_key`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid query bounds or SQLite failures.
    fn xetra_entries(&self, query: &CsvCacheQuery) -> Result<CacheResult<XetraEntry>, CacheError>;

    /// Queries imported Investing.com records for `query.source_key`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid query bounds or SQLite failures.
    fn investing_entries(
        &self,
        query: &CsvCacheQuery,
    ) -> Result<CacheResult<InvestingEntry>, CacheError>;

    /// Imports pre-existing Marketstack EOD entries idempotently without consuming API quota.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on serialization or SQLite failures.
    fn import_marketstack_eod(
        &mut self,
        entries: &[MarketstackEodEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError>;

    /// Imports pre-existing CoinMarketCap asset quotes idempotently without consuming API quota.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on serialization or SQLite failures.
    fn import_coinmarketcap_quotes(
        &mut self,
        quotes: &[CoinmarketcapAssetQuote],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError>;

    /// Imports pre-existing OpenExchangeRates snapshots idempotently without consuming API quota.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid timestamps, serialization, or SQLite failures.
    fn import_oxr_rates(
        &mut self,
        endpoint_kind: OxrEndpointKind,
        rates: &[OxrRates],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError>;

    /// Imports Xetra CSV entries under an opaque caller-supplied `source_key`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid `source_key`, serialization, or SQLite failures.
    fn import_xetra(
        &mut self,
        source_key: &str,
        entries: &[XetraEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError>;

    /// Imports Investing.com CSV entries under an opaque caller-supplied `source_key`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid `source_key`, serialization, or SQLite failures.
    fn import_investing(
        &mut self,
        source_key: &str,
        entries: &[InvestingEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError>;

    /// Lists immutable fetch and import audit records, newest first.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on SQLite failures.
    fn list_fetches(
        &self,
        provider: Option<ProviderKind>,
        limit: Option<u32>,
    ) -> Result<Vec<FetchRecord>, CacheError>;

    /// Lists all Marketstack observations linked to `fetch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on SQLite or JSON decoding failures.
    fn marketstack_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError>;

    /// Lists the full bitemporal version history for a Marketstack `(symbol, date)`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on SQLite or JSON decoding failures.
    fn marketstack_observation_history(
        &self,
        symbol: &str,
        exchange: Option<&str>,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError>;

    /// Lists all CoinMarketCap observations linked to `fetch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on SQLite or JSON decoding failures.
    fn coinmarketcap_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<CoinmarketcapAssetQuote>>, CacheError>;

    /// Lists all OpenExchangeRates observations linked to `fetch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on SQLite or JSON decoding failures.
    fn oxr_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<OxrRates>>, CacheError>;

    /// Lists all Xetra observations linked to `fetch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on SQLite or JSON decoding failures.
    fn xetra_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<XetraEntry>>, CacheError>;

    /// Lists all Investing.com observations linked to `fetch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on SQLite or JSON decoding failures.
    fn investing_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<InvestingEntry>>, CacheError>;
}
