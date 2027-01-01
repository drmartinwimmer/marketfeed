use crate::config::RemoteCacheConfig;
use crate::error::ClientError;
use crate::secrets::ClientSecrets;
use chrono::{DateTime, Utc};
use marketfeed::coinmarketcap::CoinmarketcapAssetQuote;
use marketfeed::investing::InvestingEntry;
use marketfeed::marketstack::MarketstackEodEntry;
use marketfeed::oxr::OxrRates;
use marketfeed::xetra::XetraEntry;
use marketfeed_cache::protocol::{
    CoinmarketcapQueryRequest, CsvQueryRequest, HealthResponse, MarketstackQueryRequest,
    OxrQueryRequest, ProtocolRoutes, ServerErrorResponse, UpdateCoinmarketcapRequest,
    UpdateMarketstackHistoryRequest, UpdateMarketstackRecentRequest, UpdateOxrHistoricalRequest,
    UpdateOxrLatestRequest,
};
use marketfeed_cache::{
    BatchCacheRequest, BatchCacheResponse, CacheError, CacheResult, DateRange, MarketfeedCache,
    RefreshMode, TimestampRange, UpdateReport,
};
use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;
use url::Url;

/// Internal authentication policy distinguishing public read routes from authenticated writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthMode {
    PublicRead,
    BearerWrite,
}

/// Synchronous HTTP client targeting a shared `marketfeed-server` instance.
///
/// Implements [`MarketfeedCache`], [`MarketfeedCacheAudit`], and [`MarketfeedCacheImport`] so
/// `marketfeed-series`, `marketfeed-cli`, and downstream Rust applications can treat a remote
/// server identically to local [`marketfeed_cache::SqliteCache`].
#[derive(Debug, Clone)]
pub struct RemoteCache {
    base_url: Url,
    write_token: Option<String>,
    http: Client,
}

impl RemoteCache {
    /// Builds a read-only [`RemoteCache`] from validated [`RemoteCacheConfig`].
    ///
    /// # Errors
    ///
    /// Returns [`ClientError`] if `config` fails validation or the HTTP client cannot be built.
    pub fn new(config: RemoteCacheConfig) -> Result<Self, ClientError> {
        Self::with_secrets(config, ClientSecrets::default())
    }

    /// Builds a [`RemoteCache`] from validated [`RemoteCacheConfig`] and [`ClientSecrets`].
    ///
    /// # Errors
    ///
    /// Returns [`ClientError`] if `config` or `secrets` fail validation or the HTTP client cannot
    /// be built.
    pub fn with_secrets(
        config: RemoteCacheConfig,
        secrets: ClientSecrets,
    ) -> Result<Self, ClientError> {
        config.validate()?;
        let write_token = secrets.validated_write_token()?;
        let http = Client::builder().timeout(config.timeout()).build()?;
        Ok(Self {
            base_url: config.base_url,
            write_token,
            http,
        })
    }

    /// Loads [`RemoteCacheConfig::from_default_path()`] and [`ClientSecrets::from_default_path()`]
    /// and connects to the configured server.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError`] if default configuration/secrets loading or HTTP client setup fails.
    pub fn from_default_paths() -> Result<Self, ClientError> {
        let config = RemoteCacheConfig::from_default_path()?;
        let secrets = ClientSecrets::from_default_path()?;
        Self::with_secrets(config, secrets)
    }

    /// Convenience constructor for a read-only [`RemoteCache`] targeting `base_url`.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError`] if `base_url` is invalid or the HTTP client cannot be built.
    pub fn connect(base_url: &str) -> Result<Self, ClientError> {
        Self::new(RemoteCacheConfig::from_url(base_url)?)
    }

    /// Returns the configured server base URL.
    #[must_use]
    pub const fn base_url(&self) -> &Url {
        &self.base_url
    }

    /// Returns `true` if a write bearer token is configured on this client.
    #[must_use]
    pub const fn has_write_token(&self) -> bool {
        self.write_token.is_some()
    }

    /// Queries the server's read-only health endpoint (`GET /v1/health`).
    ///
    /// # Errors
    ///
    /// Returns [`ClientError`] on transport, status, or JSON decoding failures.
    pub fn health(&self) -> Result<HealthResponse, ClientError> {
        let url = self.endpoint_url(ProtocolRoutes::HEALTH)?;
        let response = self.http.get(url).send()?;
        Self::decode_response(response)
    }

    /// Triggers an authenticated recent Marketstack EOD cache update on the server.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError`] on missing/invalid auth, transport failure, or server error.
    pub fn update_marketstack_recent(
        &self,
        symbols: &[String],
        mode: RefreshMode,
    ) -> Result<UpdateReport, ClientError> {
        let body = UpdateMarketstackRecentRequest {
            symbols: symbols.to_vec(),
            mode,
        };
        self.post_json(
            ProtocolRoutes::UPDATE_MARKETSTACK_RECENT,
            &body,
            AuthMode::BearerWrite,
        )
    }

    /// Triggers an authenticated Marketstack historical EOD cache update on the server.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError`] on missing/invalid auth, transport failure, or server error.
    pub fn update_marketstack_history(
        &self,
        symbol: &str,
        range: Option<DateRange>,
        mode: RefreshMode,
    ) -> Result<UpdateReport, ClientError> {
        let body = UpdateMarketstackHistoryRequest {
            symbol: symbol.to_string(),
            range,
            mode,
        };
        self.post_json(
            ProtocolRoutes::UPDATE_MARKETSTACK_HISTORY,
            &body,
            AuthMode::BearerWrite,
        )
    }

    /// Triggers an authenticated CoinMarketCap latest quotes cache update on the server.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError`] on missing/invalid auth, transport failure, or server error.
    pub fn update_coinmarketcap(
        &self,
        symbols: &[String],
        convert: &[String],
        mode: RefreshMode,
    ) -> Result<UpdateReport, ClientError> {
        let body = UpdateCoinmarketcapRequest {
            symbols: symbols.to_vec(),
            convert: convert.to_vec(),
            mode,
        };
        self.post_json(
            ProtocolRoutes::UPDATE_COINMARKETCAP,
            &body,
            AuthMode::BearerWrite,
        )
    }

    /// Triggers an authenticated OpenExchangeRates latest cache update on the server.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError`] on missing/invalid auth, transport failure, or server error.
    pub fn update_oxr_latest(
        &self,
        base: &str,
        mode: RefreshMode,
    ) -> Result<UpdateReport, ClientError> {
        let body = UpdateOxrLatestRequest {
            base: base.to_string(),
            mode,
        };
        self.post_json(
            ProtocolRoutes::UPDATE_OXR_LATEST,
            &body,
            AuthMode::BearerWrite,
        )
    }

    /// Triggers an authenticated OpenExchangeRates historical cache update on the server.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError`] on missing/invalid auth, transport failure, or server error.
    pub fn update_oxr_historical(
        &self,
        base: &str,
        range: DateRange,
        mode: RefreshMode,
    ) -> Result<UpdateReport, ClientError> {
        let body = UpdateOxrHistoricalRequest {
            base: base.to_string(),
            range,
            mode,
        };
        self.post_json(
            ProtocolRoutes::UPDATE_OXR_HISTORICAL,
            &body,
            AuthMode::BearerWrite,
        )
    }

    fn endpoint_url(&self, route: &str) -> Result<Url, ClientError> {
        let trimmed = route.trim_start_matches('/');
        let mut base = self.base_url.clone();
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        Ok(base.join(trimmed)?)
    }

    pub(crate) fn post_json<Req: Serialize, Resp: DeserializeOwned>(
        &self,
        route: &str,
        body: &Req,
        auth: AuthMode,
    ) -> Result<Resp, ClientError> {
        let url = self.endpoint_url(route)?;
        let mut req = self.http.post(url).json(body);
        if auth == AuthMode::BearerWrite
            && let Some(token) = &self.write_token
        {
            req = req.bearer_auth(token);
        }
        let response = req.send()?;
        Self::decode_response(response)
    }

    fn decode_response<Resp: DeserializeOwned>(response: Response) -> Result<Resp, ClientError> {
        let status = response.status();
        let bytes = response.bytes()?;
        if status.is_success() {
            return Ok(serde_json::from_slice(&bytes)?);
        }

        let parsed = serde_json::from_slice::<ServerErrorResponse>(&bytes).ok();
        let message = parsed.as_ref().map_or_else(
            || {
                let raw = String::from_utf8_lossy(&bytes).trim().to_string();
                if raw.is_empty() {
                    status.to_string()
                } else {
                    raw
                }
            },
            |err| err.message.clone(),
        );

        match status {
            StatusCode::UNAUTHORIZED => Err(ClientError::Unauthorized { message }),
            StatusCode::FORBIDDEN => Err(ClientError::Forbidden { message }),
            _ => Err(ClientError::Server {
                status: status.as_u16(),
                code: parsed.map(|err| err.code),
                message,
            }),
        }
    }
}

impl MarketfeedCache for RemoteCache {
    fn marketstack_eod(
        &self,
        symbol: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<MarketstackEodEntry>, CacheError> {
        let body = MarketstackQueryRequest {
            symbol: symbol.to_string(),
            range,
            as_of,
        };
        Ok(self.post_json(
            ProtocolRoutes::QUERY_MARKETSTACK,
            &body,
            AuthMode::PublicRead,
        )?)
    }

    fn coinmarketcap_quotes(
        &self,
        symbol: &str,
        range: Option<TimestampRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<CoinmarketcapAssetQuote>, CacheError> {
        let body = CoinmarketcapQueryRequest {
            symbol: symbol.to_string(),
            range,
            as_of,
        };
        Ok(self.post_json(
            ProtocolRoutes::QUERY_COINMARKETCAP,
            &body,
            AuthMode::PublicRead,
        )?)
    }

    fn oxr_rates(
        &self,
        base: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<OxrRates>, CacheError> {
        let body = OxrQueryRequest {
            base: base.to_string(),
            range,
            as_of,
        };
        Ok(self.post_json(ProtocolRoutes::QUERY_OXR, &body, AuthMode::PublicRead)?)
    }

    fn xetra_entries(
        &self,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<XetraEntry>, CacheError> {
        let body = CsvQueryRequest {
            source_key: source_key.to_string(),
            range,
            as_of,
        };
        Ok(self.post_json(ProtocolRoutes::QUERY_XETRA, &body, AuthMode::PublicRead)?)
    }

    fn investing_entries(
        &self,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<InvestingEntry>, CacheError> {
        let body = CsvQueryRequest {
            source_key: source_key.to_string(),
            range,
            as_of,
        };
        Ok(self.post_json(ProtocolRoutes::QUERY_INVESTING, &body, AuthMode::PublicRead)?)
    }

    fn batch_query(&self, request: &BatchCacheRequest) -> Result<BatchCacheResponse, CacheError> {
        Ok(self.post_json(ProtocolRoutes::QUERY_BATCH, request, AuthMode::PublicRead)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{NaiveDate, TimeZone};
    use googletest::prelude::*;
    use marketfeed_cache::protocol::ServerErrorCode;
    use marketfeed_cache::{
        CachedRecord, CoverageSpan, FreshnessStatus, ImportMetadata, ImportReport,
        MarketfeedCacheImport, RecordOrigin, TimeSpan, UpdateStatus,
    };
    use marketfeed_series::{
        DaySourceInputConfig, DaySourceKind, DayTrackConfig, DayValidatorConfig, SeriesConfig,
        SeriesEngine, SymbolConfig,
    };
    use mockito::{Matcher, Server};
    use rust_decimal::Decimal;
    use std::collections::BTreeMap;

    #[googletest::test]
    fn query_read_routes_omit_authorization_header_even_when_token_configured()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut server = Server::new();
        let health = HealthResponse {
            status: "ok".to_string(),
            api_version: ProtocolRoutes::API_VERSION.to_string(),
            writes_enabled: true,
        };
        let health_mock = server
            .mock("GET", ProtocolRoutes::HEALTH)
            .match_header("authorization", Matcher::Missing)
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(serde_json::to_string(&health)?)
            .create();

        let empty_xetra: CacheResult<XetraEntry> = CacheResult {
            records: Vec::new(),
            coverage: Vec::new(),
            gaps: Vec::new(),
        };
        let query_mock = server
            .mock("POST", ProtocolRoutes::QUERY_XETRA)
            .match_header("authorization", Matcher::Missing)
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(serde_json::to_string(&empty_xetra)?)
            .create();

        let cfg = RemoteCacheConfig::from_url(&server.url())?;
        let secrets = ClientSecrets::from_token("top-secret")?;
        let client = RemoteCache::with_secrets(cfg, secrets)?;
        assert_that!(client.has_write_token(), is_true());
        assert_that!(&client.health()?, eq(&health));
        assert_that!(
            client.xetra_entries("enr", None, None)?.records.len(),
            eq(0)
        );

        health_mock.assert();
        query_mock.assert();
        Ok(())
    }

    #[googletest::test]
    fn write_routes_send_bearer_token_and_surface_unauthorized_errors()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut server = Server::new();
        let report = ImportReport {
            fetch_id: 7,
            inserted_versions: 1,
            deduplicated_records: 0,
        };
        let import_mock = server
            .mock("POST", ProtocolRoutes::IMPORT_XETRA)
            .match_header("authorization", "Bearer top-secret")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(serde_json::to_string(&report)?)
            .create();

        let update_report = UpdateReport {
            status: UpdateStatus::UpToDate,
            cost_units: 0,
            inserted_versions: 0,
            deduplicated_records: 0,
            remaining_gaps: Vec::new(),
        };
        let update_mock = server
            .mock("POST", ProtocolRoutes::UPDATE_OXR_LATEST)
            .match_header("authorization", "Bearer top-secret")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(serde_json::to_string(&update_report)?)
            .create();

        let cfg = RemoteCacheConfig::from_url(&server.url())?;
        let secrets = ClientSecrets::from_token("top-secret")?;
        let mut client = RemoteCache::with_secrets(cfg, secrets)?;
        let t = Utc
            .with_ymd_and_hms(2025, 4, 4, 12, 0, 0)
            .single()
            .ok_or("t")?;
        let got_import = client.import_xetra("enr", &[], &ImportMetadata::new(t))?;
        assert_that!(got_import, eq(report));
        let got_update = client.update_oxr_latest("USD", RefreshMode::IfStale)?;
        assert_that!(&got_update, eq(&update_report));

        import_mock.assert();
        update_mock.assert();

        // Missing/rejected auth returns Unauthorized error.
        let unauth = ServerErrorResponse {
            code: ServerErrorCode::Unauthorized,
            message: "invalid bearer token".to_string(),
        };
        let unauth_mock = server
            .mock("POST", ProtocolRoutes::UPDATE_OXR_LATEST)
            .with_status(401)
            .with_header("content-type", "application/json")
            .with_body(serde_json::to_string(&unauth)?)
            .create();

        let readonly = RemoteCache::connect(&server.url())?;
        assert_that!(
            readonly.update_oxr_latest("USD", RefreshMode::IfStale),
            err(pat!(ClientError::Unauthorized { .. }))
        );
        unauth_mock.assert();
        Ok(())
    }

    #[googletest::test]
    fn series_engine_validate_over_remote_cache_issues_one_batch_http_request()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut server = Server::new();
        let d1 = NaiveDate::from_ymd_opt(2025, 1, 2).ok_or("d1")?;
        let t1 = Utc
            .with_ymd_and_hms(2025, 1, 3, 0, 0, 0)
            .single()
            .ok_or("t1")?;
        let xetra = XetraEntry {
            date: d1,
            open: Decimal::from(50),
            close: Decimal::from(51),
            high: Decimal::from(52),
            low: Decimal::from(49),
            volume: 1_000,
            volume_units: 20,
        };
        let batch_resp = BatchCacheResponse {
            xetra: BTreeMap::from([(
                "enr".to_string(),
                CacheResult {
                    records: vec![CachedRecord {
                        value: xetra,
                        fetched_at: t1,
                        origin: RecordOrigin::Import,
                    }],
                    coverage: vec![CoverageSpan {
                        span: TimeSpan::Dates(DateRange::new(d1, d1)?),
                        fetched_at: t1,
                        freshness: FreshnessStatus::Fresh,
                    }],
                    gaps: Vec::new(),
                },
            )]),
            ..BatchCacheResponse::default()
        };

        let batch_mock = server
            .mock("POST", ProtocolRoutes::QUERY_BATCH)
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(serde_json::to_string(&batch_resp)?)
            .create();

        let config = SeriesConfig {
            symbols: vec![
                SymbolConfig {
                    symbol: "EUR".to_string(),
                    base: "EUR".to_string(),
                    display: None,
                    aliases: Vec::new(),
                    day: None,
                    dividend: None,
                    split: None,
                    note: None,
                },
                SymbolConfig {
                    symbol: "ENR".to_string(),
                    base: "EUR".to_string(),
                    display: None,
                    aliases: Vec::new(),
                    day: Some(DayTrackConfig {
                        sources: vec![DaySourceInputConfig {
                            source: DaySourceKind::Xetra {
                                source_key: "enr".to_string(),
                            },
                            earliest: None,
                            latest: None,
                            scale: None,
                            exclude_dates: Vec::new(),
                            exclude_ranges: Vec::new(),
                            split_adjusted: false,
                            reason: None,
                            note: None,
                        }],
                        validator: DayValidatorConfig::default(),
                    }),
                    dividend: None,
                    split: None,
                    note: None,
                },
            ],
        };

        let client = RemoteCache::connect(&server.url())?;
        let engine = SeriesEngine::new(client, config)?;
        let report = engine.validate(None, t1, None)?;
        assert_that!(report.has_errors(), is_false());
        batch_mock.assert();
        Ok(())
    }
}
