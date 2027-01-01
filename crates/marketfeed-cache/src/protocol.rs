//! Pure `serde` wire protocol request/response DTOs and route constants shared by
//! `marketfeed-client` and `marketfeed-server` with zero HTTP transport dependencies.

use crate::model::{
    CacheResult, DateRange, ImportMetadata, OxrEndpointKind, ProviderKind, RefreshMode,
    TimestampRange,
};
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed::coinmarketcap::CoinmarketcapAssetQuote;
use marketfeed::investing::InvestingEntry;
use marketfeed::marketstack::MarketstackEodEntry;
use marketfeed::oxr::OxrRates;
use marketfeed::xetra::XetraEntry;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Canonical HTTP path constants for the `v1` shared cache wire protocol.
#[derive(Debug, Clone, Copy)]
pub struct ProtocolRoutes;

impl ProtocolRoutes {
    /// Current wire protocol version tag.
    pub const API_VERSION: &'static str = "v1";
    /// Read-only health check endpoint (`GET`).
    pub const HEALTH: &'static str = "/v1/health";

    /// Single-key Marketstack EOD cache query (`POST`).
    pub const QUERY_MARKETSTACK: &'static str = "/v1/cache/query/marketstack";
    /// Single-key CoinMarketCap quotes cache query (`POST`).
    pub const QUERY_COINMARKETCAP: &'static str = "/v1/cache/query/coinmarketcap";
    /// Single-key OpenExchangeRates cache query (`POST`).
    pub const QUERY_OXR: &'static str = "/v1/cache/query/oxr";
    /// Single-key Xetra CSV cache query (`POST`).
    pub const QUERY_XETRA: &'static str = "/v1/cache/query/xetra";
    /// Single-key Investing.com CSV cache query (`POST`).
    pub const QUERY_INVESTING: &'static str = "/v1/cache/query/investing";
    /// Multi-provider batched cache query (`POST`).
    pub const QUERY_BATCH: &'static str = "/v1/cache/batch";

    /// Audit fetch log listing (`POST`).
    pub const AUDIT_FETCHES: &'static str = "/v1/audit/fetches";
    /// Audit Marketstack observations for a fetch ID (`POST`).
    pub const AUDIT_FETCH_MARKETSTACK: &'static str = "/v1/audit/fetch/marketstack";
    /// Audit CoinMarketCap observations for a fetch ID (`POST`).
    pub const AUDIT_FETCH_COINMARKETCAP: &'static str = "/v1/audit/fetch/coinmarketcap";
    /// Audit OpenExchangeRates observations for a fetch ID (`POST`).
    pub const AUDIT_FETCH_OXR: &'static str = "/v1/audit/fetch/oxr";
    /// Audit Xetra observations for a fetch ID (`POST`).
    pub const AUDIT_FETCH_XETRA: &'static str = "/v1/audit/fetch/xetra";
    /// Audit Investing.com observations for a fetch ID (`POST`).
    pub const AUDIT_FETCH_INVESTING: &'static str = "/v1/audit/fetch/investing";
    /// Audit Marketstack observation history for `(symbol, date)` (`POST`).
    pub const AUDIT_HISTORY_MARKETSTACK: &'static str = "/v1/audit/history/marketstack";
    /// Audit CoinMarketCap observation history for `(symbol, date)` (`POST`).
    pub const AUDIT_HISTORY_COINMARKETCAP: &'static str = "/v1/audit/history/coinmarketcap";
    /// Audit OpenExchangeRates observation history for `(base, date)` (`POST`).
    pub const AUDIT_HISTORY_OXR: &'static str = "/v1/audit/history/oxr";
    /// Audit Xetra observation history for `(source_key, date)` (`POST`).
    pub const AUDIT_HISTORY_XETRA: &'static str = "/v1/audit/history/xetra";
    /// Audit Investing.com observation history for `(source_key, date)` (`POST`).
    pub const AUDIT_HISTORY_INVESTING: &'static str = "/v1/audit/history/investing";

    /// Authenticated idempotent Marketstack import (`POST`).
    pub const IMPORT_MARKETSTACK: &'static str = "/v1/import/marketstack";
    /// Authenticated idempotent CoinMarketCap import (`POST`).
    pub const IMPORT_COINMARKETCAP: &'static str = "/v1/import/coinmarketcap";
    /// Authenticated idempotent OpenExchangeRates import (`POST`).
    pub const IMPORT_OXR: &'static str = "/v1/import/oxr";
    /// Authenticated idempotent Xetra import (`POST`).
    pub const IMPORT_XETRA: &'static str = "/v1/import/xetra";
    /// Authenticated idempotent Investing.com import (`POST`).
    pub const IMPORT_INVESTING: &'static str = "/v1/import/investing";

    /// Authenticated Marketstack recent EOD cache update (`POST`).
    pub const UPDATE_MARKETSTACK_RECENT: &'static str = "/v1/update/marketstack-recent";
    /// Authenticated Marketstack historical EOD cache update (`POST`).
    pub const UPDATE_MARKETSTACK_HISTORY: &'static str = "/v1/update/marketstack-history";
    /// Authenticated CoinMarketCap latest quotes cache update (`POST`).
    pub const UPDATE_COINMARKETCAP: &'static str = "/v1/update/coinmarketcap";
    /// Authenticated OpenExchangeRates latest cache update (`POST`).
    pub const UPDATE_OXR_LATEST: &'static str = "/v1/update/oxr-latest";
    /// Authenticated OpenExchangeRates historical cache update (`POST`).
    pub const UPDATE_OXR_HISTORICAL: &'static str = "/v1/update/oxr-historical";
}

/// Response returned by `GET /v1/health`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct HealthResponse {
    /// Health status string (typically `"ok"`).
    pub status: String,
    /// Protocol API version served by this instance.
    pub api_version: String,
    /// Whether write endpoints (imports and cache updates) are configured and enabled.
    pub writes_enabled: bool,
}

/// Machine-readable error category returned by `marketfeed-server`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerErrorCode {
    /// Malformed request payload or invalid query parameters.
    BadRequest,
    /// Missing or invalid write bearer authentication token.
    Unauthorized,
    /// Write endpoints are disabled on this server instance.
    Forbidden,
    /// Requested route was not found.
    NotFound,
    /// Upstream market data provider request or credential lookup failed.
    UpstreamError,
    /// Internal storage or server execution failure.
    InternalError,
}

/// Structured JSON error payload returned by `marketfeed-server` on non-2xx responses.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ServerErrorResponse {
    /// Machine-readable error classification.
    pub code: ServerErrorCode,
    /// Human-readable diagnostic message.
    pub message: String,
}

/// Wire request for single-key Marketstack EOD cache reads.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MarketstackQueryRequest {
    /// Ticker symbol to query.
    pub symbol: String,
    /// Optional inclusive date filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<DateRange>,
    /// Optional bitemporal `as_of` cutoff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<DateTime<Utc>>,
}

/// Wire request for single-key CoinMarketCap quote cache reads.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CoinmarketcapQueryRequest {
    /// Cryptocurrency ticker symbol to query.
    pub symbol: String,
    /// Optional inclusive UTC timestamp filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<TimestampRange>,
    /// Optional bitemporal `as_of` cutoff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<DateTime<Utc>>,
}

/// Wire request for single-key OpenExchangeRates cache reads.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OxrQueryRequest {
    /// Base currency code to query.
    pub base: String,
    /// Optional inclusive date filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<DateRange>,
    /// Optional bitemporal `as_of` cutoff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<DateTime<Utc>>,
}

/// Wire request for single-key Xetra or Investing.com imported CSV cache reads.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CsvQueryRequest {
    /// Opaque `source_key` assigned during CSV import.
    pub source_key: String,
    /// Optional inclusive date filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<DateRange>,
    /// Optional bitemporal `as_of` cutoff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<DateTime<Utc>>,
}

/// Multi-provider batched cache read request eliminating N+1 network round-trips.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BatchCacheRequest {
    /// Deduplicated Marketstack EOD symbols to fetch.
    #[serde(default)]
    pub marketstack_symbols: BTreeSet<String>,
    /// Deduplicated CoinMarketCap ticker symbols to fetch.
    #[serde(default)]
    pub coinmarketcap_symbols: BTreeSet<String>,
    /// Deduplicated OpenExchangeRates base currencies to fetch.
    #[serde(default)]
    pub oxr_bases: BTreeSet<String>,
    /// Deduplicated Xetra CSV source keys to fetch.
    #[serde(default)]
    pub xetra_source_keys: BTreeSet<String>,
    /// Deduplicated Investing.com CSV source keys to fetch.
    #[serde(default)]
    pub investing_source_keys: BTreeSet<String>,
    /// Optional inclusive date filter applied to date-keyed providers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_range: Option<DateRange>,
    /// Optional inclusive UTC timestamp filter applied to CoinMarketCap queries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp_range: Option<TimestampRange>,
    /// Optional bitemporal `as_of` cutoff applied to every requested provider query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<DateTime<Utc>>,
}

impl BatchCacheRequest {
    /// Returns `true` if no keys are requested for any provider.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.marketstack_symbols.is_empty()
            && self.coinmarketcap_symbols.is_empty()
            && self.oxr_bases.is_empty()
            && self.xetra_source_keys.is_empty()
            && self.investing_source_keys.is_empty()
    }
}

/// Multi-provider batched cache read response keyed deterministically per provider.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
pub struct BatchCacheResponse {
    /// Marketstack EOD cache results keyed by requested symbol.
    #[serde(default)]
    pub marketstack: BTreeMap<String, CacheResult<MarketstackEodEntry>>,
    /// CoinMarketCap quote cache results keyed by requested symbol.
    #[serde(default)]
    pub coinmarketcap: BTreeMap<String, CacheResult<CoinmarketcapAssetQuote>>,
    /// OpenExchangeRates cache results keyed by requested base currency.
    #[serde(default)]
    pub oxr: BTreeMap<String, CacheResult<OxrRates>>,
    /// Xetra CSV cache results keyed by requested `source_key`.
    #[serde(default)]
    pub xetra: BTreeMap<String, CacheResult<XetraEntry>>,
    /// Investing.com CSV cache results keyed by requested `source_key`.
    #[serde(default)]
    pub investing: BTreeMap<String, CacheResult<InvestingEntry>>,
}

/// Wire request for listing fetch audit records.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ListFetchesRequest {
    /// Optional provider filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<ProviderKind>,
    /// Optional maximum number of rows to return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Wire request for fetching observations linked to a specific `fetch_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FetchObservationsRequest {
    /// Audit fetch identifier (`fetches.fetch_id`).
    pub fetch_id: i64,
}

/// Wire request for querying bitemporal observation version history on a calendar date.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationHistoryRequest {
    /// Provider key (`symbol`, `base`, or `source_key`).
    pub key: String,
    /// Calendar date to inspect.
    pub date: NaiveDate,
}

/// Wire request for idempotent Marketstack EOD import.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImportMarketstackRequest {
    /// Entries to import.
    pub entries: Vec<MarketstackEodEntry>,
    /// Explicit capture timestamp and optional provenance label.
    pub metadata: ImportMetadata,
}

/// Wire request for idempotent CoinMarketCap quote import.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImportCoinmarketcapRequest {
    /// Quotes to import.
    pub quotes: Vec<CoinmarketcapAssetQuote>,
    /// Explicit capture timestamp and optional provenance label.
    pub metadata: ImportMetadata,
}

/// Wire request for idempotent OpenExchangeRates snapshot import.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImportOxrRequest {
    /// Whether snapshots represent `latest` or `historical` OXR payloads.
    pub endpoint_kind: OxrEndpointKind,
    /// Rate sheets to import.
    pub rates: Vec<OxrRates>,
    /// Explicit capture timestamp and optional provenance label.
    pub metadata: ImportMetadata,
}

/// Wire request for idempotent Xetra CSV import.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImportXetraRequest {
    /// Opaque caller-chosen source key.
    pub source_key: String,
    /// Parsed Xetra entries to import.
    pub entries: Vec<XetraEntry>,
    /// Explicit capture timestamp and optional provenance label.
    pub metadata: ImportMetadata,
}

/// Wire request for idempotent Investing.com CSV import.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImportInvestingRequest {
    /// Opaque caller-chosen source key.
    pub source_key: String,
    /// Parsed Investing.com entries to import.
    pub entries: Vec<InvestingEntry>,
    /// Explicit capture timestamp and optional provenance label.
    pub metadata: ImportMetadata,
}

/// Wire request for triggering a recent Marketstack EOD cache update.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateMarketstackRecentRequest {
    /// Symbols to update in a single recent EOD batch.
    pub symbols: Vec<String>,
    /// Freshness bypass policy.
    #[serde(default)]
    pub mode: RefreshMode,
}

/// Wire request for triggering a Marketstack historical EOD cache update.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateMarketstackHistoryRequest {
    /// Target symbol to backfill or reload.
    pub symbol: String,
    /// Optional bounded date range (`None` for full-history reload).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<DateRange>,
    /// Freshness bypass policy.
    #[serde(default)]
    pub mode: RefreshMode,
}

/// Wire request for triggering a CoinMarketCap latest quotes cache update.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateCoinmarketcapRequest {
    /// Symbols to refresh.
    pub symbols: Vec<String>,
    /// Conversion currencies to request alongside `symbols`.
    #[serde(default)]
    pub convert: Vec<String>,
    /// Freshness bypass policy.
    #[serde(default)]
    pub mode: RefreshMode,
}

/// Wire request for triggering an OpenExchangeRates `/api/latest.json` cache update.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateOxrLatestRequest {
    /// Base currency code.
    pub base: String,
    /// Freshness bypass policy.
    #[serde(default)]
    pub mode: RefreshMode,
}

/// Wire request for triggering an OpenExchangeRates `/api/historical/{date}.json` cache update.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateOxrHistoricalRequest {
    /// Base currency code.
    pub base: String,
    /// Inclusive historical date range to backfill.
    pub range: DateRange,
    /// Freshness bypass policy.
    #[serde(default)]
    pub mode: RefreshMode,
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use googletest::prelude::*;

    #[googletest::test]
    fn serialize_batch_cache_request_and_response_roundtrips()
    -> Result<(), Box<dyn std::error::Error>> {
        let d1 = NaiveDate::from_ymd_opt(2025, 1, 1).ok_or("d1")?;
        let d2 = NaiveDate::from_ymd_opt(2025, 4, 1).ok_or("d2")?;
        let t = Utc
            .with_ymd_and_hms(2025, 4, 4, 12, 0, 0)
            .single()
            .ok_or("t")?;

        let req = BatchCacheRequest {
            marketstack_symbols: BTreeSet::from(["AAPL".to_string(), "MSFT".to_string()]),
            coinmarketcap_symbols: BTreeSet::from(["BTC".to_string()]),
            oxr_bases: BTreeSet::from(["USD".to_string()]),
            xetra_source_keys: BTreeSet::from(["enr".to_string()]),
            investing_source_keys: BTreeSet::from(["goog".to_string()]),
            date_range: Some(DateRange::new(d1, d2)?),
            timestamp_range: None,
            as_of: Some(t),
        };
        assert_that!(req.is_empty(), is_false());

        let encoded = serde_json::to_string(&req)?;
        let decoded: BatchCacheRequest = serde_json::from_str(&encoded)?;
        assert_that!(&decoded, eq(&req));

        let resp = BatchCacheResponse::default();
        let resp_encoded = serde_json::to_string(&resp)?;
        let resp_decoded: BatchCacheResponse = serde_json::from_str(&resp_encoded)?;
        assert_that!(&resp_decoded, eq(&resp));
        Ok(())
    }

    #[googletest::test]
    fn serialize_server_error_response_and_health_roundtrips()
    -> Result<(), Box<dyn std::error::Error>> {
        let health = HealthResponse {
            status: "ok".to_string(),
            api_version: ProtocolRoutes::API_VERSION.to_string(),
            writes_enabled: true,
        };
        let decoded_health: HealthResponse =
            serde_json::from_str(&serde_json::to_string(&health)?)?;
        assert_that!(&decoded_health, eq(&health));

        let err = ServerErrorResponse {
            code: ServerErrorCode::Unauthorized,
            message: "missing bearer token".to_string(),
        };
        let decoded_err: ServerErrorResponse = serde_json::from_str(&serde_json::to_string(&err)?)?;
        assert_that!(&decoded_err, eq(&err));
        Ok(())
    }
}
