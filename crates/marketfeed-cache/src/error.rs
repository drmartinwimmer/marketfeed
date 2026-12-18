use crate::types::ProviderKind;
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed::coinmarketcap::CoinmarketcapError;
use marketfeed::marketstack::MarketstackError;
use marketfeed::oxr::OxrError;
use std::path::PathBuf;
use thiserror::Error;

/// Structured errors returned by `marketfeed-cache` operations.
#[derive(Debug, Error)]
pub enum CacheError {
    /// Failed to open, migrate, query, or commit to the SQLite database.
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// Database schema version is newer than supported by this version of `marketfeed-cache`.
    #[error(
        "database schema version {found} is newer than supported version {supported}; upgrade marketfeed-cache"
    )]
    UnsupportedSchemaVersion {
        /// Schema version recorded in `PRAGMA user_version`.
        found: u32,
        /// Highest schema version supported by this library.
        supported: u32,
    },

    /// Database schema version is negative or otherwise corrupt.
    #[error("invalid database schema version: {version}")]
    InvalidSchemaVersion {
        /// Raw `PRAGMA user_version` integer read from SQLite.
        version: i64,
    },

    /// Failed to serialize or deserialize a cached payload or configuration JSON value.
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    /// Failed to read or write a configuration or database directory on disk.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Path associated with the I/O failure.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// Query or configuration contained an invalid date range (`start > end`).
    #[error("invalid date range: start {start} is after end {end}")]
    InvalidDateRange {
        /// Inclusive start date.
        start: NaiveDate,
        /// Inclusive end date.
        end: NaiveDate,
    },

    /// Query or configuration contained an invalid timestamp range (`start > end`).
    #[error("invalid timestamp range: start {start} is after end {end}")]
    InvalidTimestampRange {
        /// Inclusive start timestamp.
        start: DateTime<Utc>,
        /// Inclusive end timestamp.
        end: DateTime<Utc>,
    },

    /// Caller passed an empty symbol list or empty required identifier.
    #[error("invalid query input: {message}")]
    InvalidQuery {
        /// Human-readable validation message.
        message: String,
    },

    /// Configuration file or struct contained an invalid schedule, cron expression, or limit.
    #[error("invalid cache configuration: {message}")]
    InvalidConfig {
        /// Human-readable configuration error detail.
        message: String,
    },

    /// Stored SQLite row contained a malformed timestamp, date, or enum tag.
    #[error("corrupt stored data in column `{column}`: {detail}")]
    CorruptData {
        /// Column or field name that failed decoding.
        column: &'static str,
        /// Decoding error detail.
        detail: String,
    },

    /// Upstream fetch required for `provider`, but no upstream client was configured.
    #[error("upstream client for {provider} is not configured")]
    UpstreamNotConfigured {
        /// Provider whose client is absent.
        provider: ProviderKind,
    },

    /// Provider quota or rate limit prevented an upstream fetch.
    #[error("{provider} quota exceeded (retry_after: {retry_after:?})")]
    QuotaExceeded {
        /// Provider that hit its configured limit.
        provider: ProviderKind,
        /// Earliest UTC timestamp when quota is expected to be available again, if known.
        retry_after: Option<DateTime<Utc>>,
    },

    /// Provider is currently in failure backoff cooldown.
    #[error("{provider} is in backoff cooldown until {retry_after}")]
    BackoffActive {
        /// Provider currently in cooldown.
        provider: ProviderKind,
        /// Earliest UTC timestamp when retries are allowed again.
        retry_after: DateTime<Utc>,
    },

    /// Upstream Marketstack request failed.
    #[error("Marketstack upstream error: {0}")]
    Marketstack(#[from] MarketstackError),

    /// Upstream CoinMarketCap request failed.
    #[error("CoinMarketCap upstream error: {0}")]
    Coinmarketcap(#[from] CoinmarketcapError),

    /// Upstream OpenExchangeRates request failed.
    #[error("OpenExchangeRates upstream error: {0}")]
    Oxr(#[from] OxrError),
}
