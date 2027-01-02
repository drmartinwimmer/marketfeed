use crate::error::ServerError;
use marketfeed::secrets::MarketfeedSecrets;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;

/// Runtime configuration for [`crate::CacheServer`].
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// Socket address to bind the HTTP listener on.
    pub bind: SocketAddr,
    /// Optional bearer token authorizing write endpoints (`import` and `update`).
    ///
    /// When `None`, all mutating endpoints fail closed with `403 Forbidden`.
    pub write_token: Option<String>,
    /// Maximum accepted HTTP request body size in bytes.
    pub max_body_bytes: usize,
    /// Provider API credentials used for authenticated `/v1/update/*` requests.
    pub secrets: MarketfeedSecrets,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), Self::DEFAULT_PORT),
            write_token: None,
            max_body_bytes: Self::DEFAULT_MAX_BODY_BYTES,
            secrets: MarketfeedSecrets::default(),
        }
    }
}

impl ServerConfig {
    /// Dedicated default TCP port for `marketfeed-server` (`18742`).
    pub const DEFAULT_PORT: u16 = 18742;

    /// Default maximum request body size (`32 MiB`) accommodating bulk historical imports.
    pub const DEFAULT_MAX_BODY_BYTES: usize = 32 * 1024 * 1024;

    /// Creates a read-only server configuration listening on `bind`.
    #[must_use]
    pub fn new(bind: SocketAddr) -> Self {
        Self {
            bind,
            ..Self::default()
        }
    }

    /// Configures an inline bearer token enabling authenticated write endpoints.
    ///
    /// # Errors
    ///
    /// Returns [`ServerError::EmptyWriteToken`] if `token` is empty or whitespace-only.
    pub fn with_write_token(mut self, token: impl Into<String>) -> Result<Self, ServerError> {
        let trimmed = token.into().trim().to_string();
        if trimmed.is_empty() {
            return Err(ServerError::EmptyWriteToken);
        }
        self.write_token = Some(trimmed);
        Ok(self)
    }

    /// Reads and trims a write bearer token from `path`.
    ///
    /// # Errors
    ///
    /// Returns [`ServerError::Io`] if unreadable or [`ServerError::EmptyWriteToken`] if blank.
    pub fn with_write_token_file(self, path: &Path) -> Result<Self, ServerError> {
        let raw = fs::read_to_string(path).map_err(|source| ServerError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        self.with_write_token(raw)
    }

    /// Sets the maximum accepted HTTP request body size in bytes.
    #[must_use]
    pub const fn with_max_body_bytes(mut self, max_body_bytes: usize) -> Self {
        self.max_body_bytes = max_body_bytes;
        self
    }

    /// Configures upstream provider credentials used by `/v1/update/*` endpoints.
    #[must_use]
    pub fn with_secrets(mut self, secrets: MarketfeedSecrets) -> Self {
        self.secrets = secrets;
        self
    }

    /// Validates configuration invariants.
    ///
    /// # Errors
    ///
    /// Returns [`ServerError::InvalidConfig`] or [`ServerError::EmptyWriteToken`] if invalid.
    pub fn validate(&self) -> Result<(), ServerError> {
        if self.max_body_bytes == 0 {
            return Err(ServerError::InvalidConfig {
                message: "max_body_bytes must be greater than zero".to_string(),
            });
        }
        if let Some(token) = &self.write_token
            && token.trim().is_empty()
        {
            return Err(ServerError::EmptyWriteToken);
        }
        Ok(())
    }
}
