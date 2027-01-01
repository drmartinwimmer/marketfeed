use chrono::NaiveDate;
use marketfeed::coinmarketcap::CoinmarketcapError;
use marketfeed::investing::InvestingError;
use marketfeed::marketstack::MarketstackError;
use marketfeed::oxr::OxrError;
use marketfeed::secrets::MarketfeedSecretsError;
use marketfeed::xetra::XetraError;
#[cfg(feature = "cache")]
use marketfeed_cache::CacheError;
#[cfg(feature = "remote")]
use marketfeed_client::ClientError;
#[cfg(feature = "series")]
use marketfeed_series::SeriesError;
#[cfg(feature = "cache")]
use std::io;
use std::num::NonZero;
#[cfg(feature = "cache")]
use std::path::PathBuf;

/// Error type for `marketfeed` CLI command execution.
#[derive(Debug, thiserror::Error)]
pub(crate) enum CliError {
    /// Supplied date range has `start > end`.
    #[error("invalid date range: start {start} is after end {end}")]
    InvalidDateRange {
        /// Inclusive start date.
        start: NaiveDate,
        /// Inclusive end date.
        end: NaiveDate,
    },

    /// Requested OXR live historical range exceeded `--max-days` safety ceiling.
    #[error(
        "OXR live historical range spans {requested} days, exceeding --max-days ceiling of {max_days}"
    )]
    OxrLiveMaxDaysExceeded {
        /// Total inclusive calendar days requested.
        requested: u64,
        /// Configured safety ceiling.
        max_days: NonZero<u32>,
    },
    /// Only one of `--from` or `--to` was provided.
    #[cfg(feature = "cache")]
    #[error("invalid argument: `--from` and `--to` must be provided together")]
    IncompleteDateRange,

    /// OXR historical sync was requested without an explicit `--from`/`--to` range.
    #[cfg(feature = "series")]
    #[error("invalid argument: OXR historical update requires `--from` and `--to`")]
    OxrHistoryRequiresDateRange,

    /// Failed to load provider secrets configuration.
    #[error(transparent)]
    Secrets(#[from] MarketfeedSecretsError),

    /// Marketstack provider error.
    #[error(transparent)]
    Marketstack(#[from] MarketstackError),

    /// CoinMarketCap provider error.
    #[error(transparent)]
    Coinmarketcap(#[from] CoinmarketcapError),

    /// OpenExchangeRates provider error.
    #[error(transparent)]
    Oxr(#[from] OxrError),

    /// Xetra CSV reader error.
    #[error(transparent)]
    Xetra(#[from] XetraError),

    /// Investing.com CSV reader error.
    #[error(transparent)]
    Investing(#[from] InvestingError),

    /// `--server` cannot be combined with local `--cache-db` or `--cache-config` overrides.
    #[cfg(feature = "remote")]
    #[error(
        "invalid argument: `--server` cannot be combined with local `--cache-db` or `--cache-config`"
    )]
    ConflictingCacheFlags,

    /// `--write-token-file` requires `--server`.
    #[cfg(feature = "remote")]
    #[error("invalid argument: `--write-token-file` requires `--server`")]
    WriteTokenRequiresServer,

    /// Cache layer error.
    #[cfg(feature = "cache")]
    #[error(transparent)]
    Cache(#[from] CacheError),

    /// Remote HTTP client error.
    #[cfg(feature = "remote")]
    #[error(transparent)]
    Client(#[from] ClientError),

    /// Series or validation layer error.
    #[cfg(feature = "series")]
    #[error(transparent)]
    Series(#[from] SeriesError),

    /// JSON serialization or deserialization error.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// Filesystem I/O error with path context.
    #[cfg(feature = "cache")]
    #[error("I/O error accessing '{path}': {source}")]
    IoPath {
        /// File path involved.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: io::Error,
    },
}

/// Structured command outcome distinguishing normal completion from validation threshold breaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CliOutcome {
    /// Command completed cleanly (exit code `0`).
    Success,
    /// `validate` ran cleanly and emitted JSON on `stdout`, but found diagnostics at or above
    /// `--fail-on` (exit code `3`).
    #[cfg(feature = "series")]
    ValidationFailed,
}

/// Output returned by CLI command execution for `main` to print and map to an exit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CliOutput {
    /// Optional JSON payload to emit on `stdout`.
    pub(crate) json: Option<String>,
    /// Execution outcome mapped to the process exit code.
    pub(crate) outcome: CliOutcome,
}

impl CliOutput {
    pub(crate) const fn empty_success() -> Self {
        Self {
            json: None,
            outcome: CliOutcome::Success,
        }
    }

    pub(crate) const fn success(json: String) -> Self {
        Self {
            json: Some(json),
            outcome: CliOutcome::Success,
        }
    }
}
