use crate::types::FetchOutcome;
use marketfeed::coinmarketcap::{
    CoinmarketcapClient, CoinmarketcapError, CoinmarketcapQuotesRequest,
    CoinmarketcapQuotesResponse,
};
use marketfeed::marketstack::{
    MarketstackClient, MarketstackEodRequest, MarketstackEodResponse, MarketstackError,
};
use marketfeed::oxr::{OxrClient, OxrError, OxrHistoricalRequest, OxrLatestRequest, OxrRates};
use std::num::NonZero;

/// Upstream Marketstack page transport used by [`crate::SqliteCache`].
pub trait MarketstackUpstream: Send + Sync {
    /// Fetches a single `/v2/eod` page with explicit `limit` and `offset`.
    ///
    /// # Errors
    ///
    /// Returns [`MarketstackError`] when the upstream request fails.
    fn eod_page(
        &self,
        request: &MarketstackEodRequest,
        limit: NonZero<u16>,
        offset: u32,
    ) -> Result<MarketstackEodResponse, MarketstackError>;
}

impl MarketstackUpstream for MarketstackClient {
    fn eod_page(
        &self,
        request: &MarketstackEodRequest,
        limit: NonZero<u16>,
        offset: u32,
    ) -> Result<MarketstackEodResponse, MarketstackError> {
        Self::eod_page(self, request, limit, offset)
    }
}

/// Upstream CoinMarketCap transport used by [`crate::SqliteCache`].
pub trait CoinmarketcapUpstream: Send + Sync {
    /// Fetches `/v2/cryptocurrency/quotes/latest`.
    ///
    /// # Errors
    ///
    /// Returns [`CoinmarketcapError`] when the upstream request fails.
    fn quotes_latest(
        &self,
        request: &CoinmarketcapQuotesRequest,
    ) -> Result<CoinmarketcapQuotesResponse, CoinmarketcapError>;
}

impl CoinmarketcapUpstream for CoinmarketcapClient {
    fn quotes_latest(
        &self,
        request: &CoinmarketcapQuotesRequest,
    ) -> Result<CoinmarketcapQuotesResponse, CoinmarketcapError> {
        Self::quotes_latest(self, request)
    }
}

/// Upstream OpenExchangeRates transport used by [`crate::SqliteCache`].
pub trait OxrUpstream: Send + Sync {
    /// Fetches `/api/latest.json`.
    ///
    /// # Errors
    ///
    /// Returns [`OxrError`] when the upstream request fails.
    fn latest(&self, request: &OxrLatestRequest) -> Result<OxrRates, OxrError>;

    /// Fetches `/api/historical/{date}.json`.
    ///
    /// # Errors
    ///
    /// Returns [`OxrError`] when the upstream request fails.
    fn historical(&self, request: &OxrHistoricalRequest) -> Result<OxrRates, OxrError>;
}

impl OxrUpstream for OxrClient {
    fn latest(&self, request: &OxrLatestRequest) -> Result<OxrRates, OxrError> {
        Self::latest(self, request)
    }

    fn historical(&self, request: &OxrHistoricalRequest) -> Result<OxrRates, OxrError> {
        Self::historical(self, request)
    }
}

/// Classifies upstream provider errors for audit logging and throttle cost attribution.
pub(crate) struct UpstreamErrorClassifier;

impl UpstreamErrorClassifier {
    /// Classifies a [`MarketstackError`] into `(FetchOutcome, provider_reached_cost_units)`.
    #[must_use]
    pub(crate) fn classify_marketstack(err: &MarketstackError) -> (FetchOutcome, u64) {
        match err {
            MarketstackError::UnexpectedStatus { status: 429, .. } => {
                (FetchOutcome::RateLimited, 1)
            }
            MarketstackError::Server(server)
                if server.code.contains("rate_limit") || server.code.contains("usage_limit") =>
            {
                (FetchOutcome::RateLimited, 1)
            }
            MarketstackError::UnexpectedStatus { .. }
            | MarketstackError::Server(_)
            | MarketstackError::Json(_) => (FetchOutcome::Error, 1),
            MarketstackError::MissingAccessKey
            | MarketstackError::MissingSymbols
            | MarketstackError::InvalidPaginationLimit { .. }
            | MarketstackError::InvalidBaseUrl(_)
            | MarketstackError::Http(_) => (FetchOutcome::Error, 0),
        }
    }

    /// Classifies a [`CoinmarketcapError`] into `(FetchOutcome, provider_reached_cost_units)`.
    #[must_use]
    pub(crate) fn classify_coinmarketcap(err: &CoinmarketcapError) -> (FetchOutcome, u64) {
        match err {
            CoinmarketcapError::UnexpectedStatus { status: 429, .. }
            | CoinmarketcapError::Server {
                error_code: 1008..=1011,
                ..
            } => (FetchOutcome::RateLimited, 1),
            CoinmarketcapError::UnexpectedStatus { .. }
            | CoinmarketcapError::Server { .. }
            | CoinmarketcapError::Json(_) => (FetchOutcome::Error, 1),
            CoinmarketcapError::MissingApiKey
            | CoinmarketcapError::MissingSymbols
            | CoinmarketcapError::InvalidBaseUrl(_)
            | CoinmarketcapError::Http(_) => (FetchOutcome::Error, 0),
        }
    }

    /// Classifies an [`OxrError`] into `(FetchOutcome, provider_reached_cost_units)`.
    #[must_use]
    pub(crate) fn classify_oxr(err: &OxrError) -> (FetchOutcome, u64) {
        match err {
            OxrError::UnexpectedStatus { status: 429, .. } => (FetchOutcome::RateLimited, 1),
            OxrError::Server(server) if server.status == 429 => (FetchOutcome::RateLimited, 1),
            OxrError::UnexpectedStatus { .. } | OxrError::Server(_) | OxrError::Json(_) => {
                (FetchOutcome::Error, 1)
            }
            OxrError::MissingAppId | OxrError::InvalidBaseUrl(_) | OxrError::Http(_) => {
                (FetchOutcome::Error, 0)
            }
        }
    }
}
