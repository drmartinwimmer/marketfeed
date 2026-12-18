mod queries;
mod spans;

pub use queries::{
    CoinmarketcapCacheQuery, CsvCacheQuery, ImportMetadata, ImportReport, MarketstackCacheQuery,
    OxrCacheQuery,
};
pub(crate) use spans::SpanNormalizer;
pub use spans::{
    CacheGap, CoverageSpan, DateRange, FreshnessStatus, GapReason, TimeSpan, TimestampRange,
};

use crate::error::CacheError;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Identifies a market data source supported by `marketfeed-cache`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// Marketstack REST API (`/v2/eod`).
    Marketstack,
    /// CoinMarketCap Pro REST API (`/v2/cryptocurrency/quotes/latest`).
    Coinmarketcap,
    /// OpenExchangeRates REST API (`/api/latest.json` and `/api/historical/*.json`).
    Oxr,
    /// Deutsche Börse / Xetra historical CSV exports.
    Xetra,
    /// Investing.com historical CSV exports.
    Investing,
}

impl ProviderKind {
    /// Returns the canonical snake_case database identifier for this provider.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Marketstack => "marketstack",
            Self::Coinmarketcap => "coinmarketcap",
            Self::Oxr => "oxr",
            Self::Xetra => "xetra",
            Self::Investing => "investing",
        }
    }

    /// Parses a provider identifier stored in SQLite.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::CorruptData`] if `raw` does not match a known provider.
    pub fn parse_db_str(raw: &str) -> Result<Self, CacheError> {
        match raw {
            "marketstack" => Ok(Self::Marketstack),
            "coinmarketcap" => Ok(Self::Coinmarketcap),
            "oxr" => Ok(Self::Oxr),
            "xetra" => Ok(Self::Xetra),
            "investing" => Ok(Self::Investing),
            other => Err(CacheError::CorruptData {
                column: "provider",
                detail: format!("unknown provider `{other}`"),
            }),
        }
    }
}

impl fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Indicates whether a stored record originated from a live upstream API call or a manual import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordOrigin {
    /// Retrieved from a live upstream provider endpoint.
    LiveFetch,
    /// Ingested through a generic historical import API.
    Import,
}

impl RecordOrigin {
    /// Returns the canonical database tag for this origin.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LiveFetch => "live_fetch",
            Self::Import => "import",
        }
    }

    /// Parses a [`RecordOrigin`] tag from SQLite.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::CorruptData`] if `raw` is unrecognized.
    pub fn parse_db_str(raw: &str) -> Result<Self, CacheError> {
        match raw {
            "live_fetch" => Ok(Self::LiveFetch),
            "import" => Ok(Self::Import),
            other => Err(CacheError::CorruptData {
                column: "origin",
                detail: format!("unknown record origin `{other}`"),
            }),
        }
    }
}

/// Outcome recorded for an entry in the immutable `fetches` audit log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FetchOutcome {
    /// Request or import completed successfully.
    Success,
    /// Upstream provider rejected the request with a rate-limit / HTTP 429 response.
    RateLimited,
    /// Upstream request failed with a transport, server, or decoding error.
    Error,
}

impl FetchOutcome {
    /// Returns the canonical database tag for this outcome.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::RateLimited => "rate_limited",
            Self::Error => "error",
        }
    }

    /// Parses a [`FetchOutcome`] tag from SQLite.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::CorruptData`] if `raw` is unrecognized.
    pub fn parse_db_str(raw: &str) -> Result<Self, CacheError> {
        match raw {
            "success" => Ok(Self::Success),
            "rate_limited" => Ok(Self::RateLimited),
            "error" => Ok(Self::Error),
            other => Err(CacheError::CorruptData {
                column: "outcome",
                detail: format!("unknown fetch outcome `{other}`"),
            }),
        }
    }
}

/// Distinguishes OpenExchangeRates `/api/latest.json` snapshots from `/api/historical/{date}.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OxrEndpointKind {
    /// Snapshot from `/api/latest.json`.
    Latest,
    /// Closed daily snapshot from `/api/historical/{date}.json`.
    Historical,
}

impl OxrEndpointKind {
    /// Returns the canonical database tag for this endpoint kind.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Latest => "latest",
            Self::Historical => "historical",
        }
    }

    /// Parses an [`OxrEndpointKind`] tag from SQLite.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::CorruptData`] if `raw` is unrecognized.
    pub fn parse_db_str(raw: &str) -> Result<Self, CacheError> {
        match raw {
            "latest" => Ok(Self::Latest),
            "historical" => Ok(Self::Historical),
            other => Err(CacheError::CorruptData {
                column: "endpoint_kind",
                detail: format!("unknown OXR endpoint kind `{other}`"),
            }),
        }
    }
}

/// Controls how a cache query interacts with upstream providers and throttling limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CachePolicy {
    /// Serve from cache when fresh and covered; fetch missing/stale spans upstream and fail if
    /// quota/backoff prevents fetching.
    #[default]
    CacheOrFetch,
    /// Serve strictly from local SQLite without performing any network I/O.
    CacheOnly,
    /// Bypass freshness checks and fetch upstream (still respecting throttling and backoff).
    ForceRefresh,
    /// Serve from cache when fresh; fetch missing/stale spans upstream when budget permits, or
    /// gracefully return stale cached records alongside explicit [`CacheGap`] entries if throttled
    /// or in backoff.
    StaleOnThrottle,
}

/// A single lossless provider observation paired with its cache provenance.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct CachedRecord<T> {
    /// Untransformed provider record from `marketfeed`.
    pub value: T,
    /// UTC timestamp when this version was first fetched or imported.
    pub fetched_at: DateTime<Utc>,
    /// Whether this record came from a live upstream fetch or an import.
    pub origin: RecordOrigin,
}

/// Structured wire-ready envelope returned by cache queries.
///
/// `records`, `coverage`, and `gaps` are guaranteed to be chronologically ordered, with
/// `coverage` and `gaps` normalized to non-overlapping spans per scope.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
pub struct CacheResult<T> {
    /// Lossless cached observations matching the query, ordered chronologically.
    pub records: Vec<CachedRecord<T>>,
    /// Canonical non-overlapping covered spans with freshness metadata.
    pub coverage: Vec<CoverageSpan>,
    /// Canonical non-overlapping uncovered spans detailing offline/quota/failure gaps.
    pub gaps: Vec<CacheGap>,
}

impl<T> CacheResult<T> {
    /// Returns `true` if any covered span in this result is stale.
    #[must_use]
    pub fn has_stale_data(&self) -> bool {
        self.coverage
            .iter()
            .any(|span| matches!(span.freshness, FreshnessStatus::Stale { .. }))
    }

    /// Returns `true` if any requested span could not be covered.
    #[must_use]
    pub fn has_gaps(&self) -> bool {
        !self.gaps.is_empty()
    }
}

/// Immutable audit row from the SQLite `fetches` table.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct FetchRecord {
    /// Monotonic SQLite primary key for this fetch or import batch.
    pub fetch_id: i64,
    /// Provider targeted by this fetch or import.
    pub provider: ProviderKind,
    /// Logical endpoint or operation identifier (e.g., `"eod"`, `"quotes_latest"`, `"csv_import"`).
    pub endpoint: String,
    /// Whether this record came from a live upstream fetch or an import.
    pub origin: RecordOrigin,
    /// UTC timestamp when the fetch or import was recorded.
    pub fetched_at: DateTime<Utc>,
    /// Normalized JSON representation of the request or import parameters.
    pub request_json: String,
    /// Outcome of the attempt (`Success`, `RateLimited`, or `Error`).
    pub outcome: FetchOutcome,
    /// Optional error message when `outcome != FetchOutcome::Success`.
    pub error_message: Option<String>,
    /// Provider-native quota cost charged (0 for imports).
    pub cost_units: u64,
    /// Number of observations associated with this fetch or import.
    pub row_count: u64,
    /// Optional human- or caller-supplied provenance label.
    pub provenance: Option<String>,
}

/// Complete bitemporal version metadata for an observation returned by audit queries.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ObservationVersion<T> {
    /// Internal SQLite row identifier for this observation version.
    pub observation_id: i64,
    /// UTC timestamp when this distinct payload was first observed.
    pub first_fetched_at: DateTime<Utc>,
    /// Latest UTC timestamp when an identical payload was re-confirmed.
    pub last_confirmed_at: DateTime<Utc>,
    /// Whether this observation version originated from a live fetch or import.
    pub origin: RecordOrigin,
    /// Lossless provider payload.
    pub value: T,
}
