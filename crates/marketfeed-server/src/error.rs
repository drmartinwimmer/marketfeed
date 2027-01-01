use marketfeed::secrets::MarketfeedSecretsError;
use marketfeed_cache::CacheError;
use std::net::SocketAddr;
use std::path::PathBuf;
use thiserror::Error;

/// Structured errors returned by `marketfeed-server`.
#[derive(Debug, Error)]
pub enum ServerError {
    /// Failed to read a configuration or write-token file from disk.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Path associated with the I/O failure.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// Could not determine the default user configuration directory.
    #[error("could not determine default user configuration directory for marketfeed server")]
    DefaultDirUnavailable,

    /// Failed to parse a server JSON secrets file.
    #[error("failed to parse JSON file {path}: {source}")]
    JsonFile {
        /// Path to the malformed JSON file.
        path: PathBuf,
        /// Underlying JSON decoding error.
        #[source]
        source: serde_json::Error,
    },

    /// Configured write bearer token (inline or from file) is empty or whitespace-only.
    #[error("write bearer token must not be empty")]
    EmptyWriteToken,

    /// Server configuration contains an invalid setting.
    #[error("invalid server configuration: {message}")]
    InvalidConfig {
        /// Human-readable validation message.
        message: String,
    },

    /// Failed to bind TCP listener on the requested socket address.
    #[error("failed to bind TCP listener on {addr}: {source}")]
    Bind {
        /// Socket address that failed to bind.
        addr: SocketAddr,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// Failed to inspect local socket address or accept TCP connections.
    #[error("server network error: {0}")]
    Network(#[from] std::io::Error),

    /// Failed to open or initialize the underlying SQLite cache.
    #[error("cache error: {0}")]
    Cache(#[from] CacheError),

    /// Failed to load provider API secrets.
    #[error("secrets error: {0}")]
    Secrets(#[from] MarketfeedSecretsError),
}
