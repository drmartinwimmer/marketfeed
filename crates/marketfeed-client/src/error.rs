use marketfeed_cache::CacheError;
use marketfeed_cache::protocol::ServerErrorCode;
use std::path::PathBuf;
use thiserror::Error;

/// Structured errors returned by [`crate::RemoteCache`] and [`crate::RemoteCacheConfig`].
#[derive(Debug, Error)]
pub enum ClientError {
    /// Configured server base URL is invalid or uses an unsupported scheme.
    #[error("invalid marketfeed-server base URL `{url}`: {reason}")]
    InvalidBaseUrl {
        /// Raw URL string provided by the caller.
        url: String,
        /// Explanation of why the URL was rejected.
        reason: String,
    },

    /// Configured write bearer token (inline or from file) is empty or whitespace-only.
    #[error("write bearer token must not be empty")]
    EmptyWriteToken,

    /// Client configuration contained an invalid setting.
    #[error("invalid client configuration: {message}")]
    InvalidConfig {
        /// Human-readable validation message.
        message: String,
    },

    /// Could not determine the default user configuration directory.
    #[error("could not determine default user configuration directory for marketfeed client")]
    DefaultDirUnavailable,

    /// Failed to read a configuration or write bearer token file from disk.
    #[error("failed to read file {path}: {source}")]
    Io {
        /// Path to the unreadable file.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// Failed to parse a client configuration or secrets JSON file.
    #[error("failed to parse JSON file {path}: {source}")]
    JsonFile {
        /// Path to the malformed JSON file.
        path: PathBuf,
        /// Underlying JSON decoding error.
        #[source]
        source: serde_json::Error,
    },

    /// Failed to construct an endpoint URL relative to the configured base URL.
    #[error("failed to construct endpoint URL: {0}")]
    Url(#[from] url::ParseError),

    /// HTTP transport or TLS error communicating with `marketfeed-server`.
    #[error("HTTP transport error: {0}")]
    Http(#[from] reqwest::Error),

    /// Failed to decode a JSON response from `marketfeed-server`.
    #[error("JSON decoding error: {0}")]
    Json(#[from] serde_json::Error),

    /// Server rejected a write request with `401 Unauthorized`.
    #[error("unauthorized write request: {message}")]
    Unauthorized {
        /// Diagnostic message returned by the server.
        message: String,
    },

    /// Server rejected a write request with `403 Forbidden` (e.g., writes disabled).
    #[error("forbidden write request: {message}")]
    Forbidden {
        /// Diagnostic message returned by the server.
        message: String,
    },

    /// Server returned a non-success HTTP status code.
    #[error("server returned HTTP {status}: {message}")]
    Server {
        /// HTTP status code returned by the server.
        status: u16,
        /// Optional structured server error category decoded from JSON.
        code: Option<ServerErrorCode>,
        /// Diagnostic message returned by the server.
        message: String,
    },
}

impl From<ClientError> for CacheError {
    fn from(err: ClientError) -> Self {
        match err {
            ClientError::Unauthorized { message } | ClientError::Forbidden { message } => {
                Self::Unauthorized { message }
            }
            ClientError::Server {
                status,
                code: Some(ServerErrorCode::BadRequest),
                message,
            } => Self::InvalidInput {
                message: format!("HTTP {status}: {message}"),
            },
            ClientError::Server {
                status, message, ..
            } => Self::Remote {
                status: Some(status),
                message,
            },
            other => Self::Remote {
                status: None,
                message: other.to_string(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    #[googletest::test]
    fn convert_client_error_into_cache_error_preserves_auth_and_status() {
        let auth: CacheError = ClientError::Unauthorized {
            message: "bad token".to_string(),
        }
        .into();
        assert_that!(auth, pat!(CacheError::Unauthorized { .. }));

        let srv: CacheError = ClientError::Server {
            status: 502,
            code: Some(ServerErrorCode::UpstreamError),
            message: "upstream failed".to_string(),
        }
        .into();
        assert_that!(
            srv,
            pat!(CacheError::Remote {
                status: some(eq(&502)),
                ..
            })
        );
    }
}
