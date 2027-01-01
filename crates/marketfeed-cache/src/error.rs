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

    /// Database schema version is negative or out of range.
    #[error("invalid database schema version: {version}")]
    InvalidSchemaVersion {
        /// Raw `PRAGMA user_version` integer read from SQLite.
        version: i64,
    },

    /// Failed to serialize or deserialize a cached payload, fetch metadata, or configuration JSON.
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    /// Failed to read or create a configuration file or database directory on disk.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Path associated with the I/O failure.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// Could not determine the default user configuration or data directory.
    #[error("could not determine default user directory for marketfeed cache")]
    DefaultDirUnavailable,

    /// Query or range contained `start > end`.
    #[error("invalid date range: start {start} is after end {end}")]
    InvalidDateRange {
        /// Inclusive start date.
        start: NaiveDate,
        /// Inclusive end date.
        end: NaiveDate,
    },

    /// Timestamp range contained `start > end`.
    #[error("invalid timestamp range: start {start} is after end {end}")]
    InvalidTimestampRange {
        /// Inclusive start timestamp.
        start: DateTime<Utc>,
        /// Inclusive end timestamp.
        end: DateTime<Utc>,
    },

    /// Caller passed an empty symbol list or empty required identifier.
    #[error("invalid query input: {message}")]
    InvalidInput {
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

    /// Upstream Marketstack request failed.
    #[error("Marketstack upstream error: {0}")]
    Marketstack(#[from] MarketstackError),

    /// Upstream CoinMarketCap request failed.
    #[error("CoinMarketCap upstream error: {0}")]
    Coinmarketcap(#[from] CoinmarketcapError),

    /// Upstream OpenExchangeRates request failed.
    #[error("OpenExchangeRates upstream error: {0}")]
    Oxr(#[from] OxrError),

    /// Remote cache rejected a request due to missing or invalid write authentication.
    #[error("remote cache authorization failed: {message}")]
    Unauthorized {
        /// Human-readable authorization error message.
        message: String,
    },

    /// Remote cache server request failed due to transport error or non-success HTTP status.
    #[error("remote cache error{}: {message}", status.map(|s| format!(" (HTTP {s})")).unwrap_or_default())]
    Remote {
        /// Optional HTTP status code returned by the remote server (`None` for transport failures).
        status: Option<u16>,
        /// Human-readable error message.
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    #[googletest::test]
    fn format_error_messages_includes_context() -> Result<(), Box<dyn std::error::Error>> {
        let err = CacheError::UnsupportedSchemaVersion {
            found: 9,
            supported: 1,
        };
        assert_that!(err.to_string(), contains_substring("version 9"));
        assert_that!(err.to_string(), contains_substring("version 1"));

        let d1 = NaiveDate::from_ymd_opt(2025, 4, 5).ok_or("date")?;
        let d2 = NaiveDate::from_ymd_opt(2025, 4, 1).ok_or("date")?;
        let range_err = CacheError::InvalidDateRange { start: d1, end: d2 };
        assert_that!(range_err.to_string(), contains_substring("2025-04-05"));
        Ok(())
    }
}
