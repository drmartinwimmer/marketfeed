use marketfeed::coinmarketcap::CoinmarketcapError;
use marketfeed::investing::InvestingError;
use marketfeed::marketstack::MarketstackError;
use marketfeed::oxr::OxrError;
use marketfeed::secrets::MarketfeedSecretsError;
use marketfeed::xetra::XetraError;
#[cfg(feature = "cache")]
use marketfeed_cache::CacheError;
#[cfg(feature = "series")]
use marketfeed_series::SeriesError;
#[cfg(feature = "cache")]
use std::io;
#[cfg(feature = "cache")]
use std::path::PathBuf;

/// Error type for `marketfeed` CLI command execution.
#[derive(Debug, thiserror::Error)]
pub(crate) enum CliError {
    /// Failed to resolve OS configuration or data directory.
    #[cfg(feature = "cache")]
    #[error("could not determine default user directory for marketfeed")]
    DefaultDirUnavailable,

    /// Invalid combination of CLI arguments or values.
    #[cfg(feature = "cache")]
    #[error("invalid argument: {message}")]
    InvalidArgument {
        /// Human-readable reason.
        message: String,
    },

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

    /// Cache layer error.
    #[cfg(feature = "cache")]
    #[error(transparent)]
    Cache(#[from] CacheError),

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
