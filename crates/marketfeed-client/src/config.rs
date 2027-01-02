use crate::error::ClientError;
use api_manifest::ConfigFile;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use url::Url;

/// Declarative client configuration for connecting [`crate::RemoteCache`] to a `marketfeed-server`
/// instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ConfigFile)]
#[config_file("client.json")]
#[serde(deny_unknown_fields)]
pub struct RemoteCacheConfig {
    /// Base URL of the `marketfeed-server` instance (for example, `http://127.0.0.1:18742`).
    pub base_url: Url,
    /// End-to-end HTTP request timeout in seconds.
    #[serde(default = "RemoteCacheConfig::default_timeout_seconds")]
    pub timeout_seconds: u64,
}

impl RemoteCacheConfig {
    /// Standard client configuration file name (`"client.json"`).
    pub const FILE_NAME: &'static str = "client.json";
    /// Default HTTP request timeout in seconds (`60`).
    pub const DEFAULT_TIMEOUT_SECONDS: u64 = 60;
    /// Default HTTP request timeout (`60` seconds).
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(Self::DEFAULT_TIMEOUT_SECONDS);

    const fn default_timeout_seconds() -> u64 {
        Self::DEFAULT_TIMEOUT_SECONDS
    }

    /// Returns the default OS configuration file path (`<config_dir>/marketfeed/client.json`).
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::DefaultDirUnavailable`] if the user configuration directory cannot
    /// be determined.
    pub fn default_path() -> Result<PathBuf, ClientError> {
        let dirs =
            ProjectDirs::from("", "", "marketfeed").ok_or(ClientError::DefaultDirUnavailable)?;
        Ok(dirs.config_dir().join(Self::FILE_NAME))
    }

    /// Loads and validates [`RemoteCacheConfig`] from `<config_dir>/marketfeed/client.json`.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError`] if the configuration directory is unavailable or the file is
    /// missing, unreadable, malformed, or invalid.
    pub fn from_default_path() -> Result<Self, ClientError> {
        let path = Self::default_path()?;
        Self::from_path(&path)
    }

    /// Loads and validates [`RemoteCacheConfig`] from an explicit JSON file path.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Io`], [`ClientError::JsonFile`], or a validation error if invalid.
    pub fn from_path(path: &Path) -> Result<Self, ClientError> {
        let content = fs::read_to_string(path).map_err(|source| ClientError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let config: Self =
            serde_json::from_str(&content).map_err(|source| ClientError::JsonFile {
                path: path.to_path_buf(),
                source,
            })?;
        config.validate()?;
        Ok(config)
    }

    /// Creates a configuration targeting `base_url` with [`Self::DEFAULT_TIMEOUT`].
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidBaseUrl`] if `base_url` is not an `http` or `https` URL
    /// with a valid host.
    pub fn new(base_url: Url) -> Result<Self, ClientError> {
        let config = Self {
            base_url,
            timeout_seconds: Self::DEFAULT_TIMEOUT_SECONDS,
        };
        config.validate()?;
        Ok(config)
    }

    /// Parses `base_url` and creates a configuration with [`Self::DEFAULT_TIMEOUT`].
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidBaseUrl`] if `base_url` cannot be parsed or uses an
    /// unsupported scheme.
    pub fn from_url(base_url: &str) -> Result<Self, ClientError> {
        let parsed = Url::parse(base_url).map_err(|err| ClientError::InvalidBaseUrl {
            url: base_url.to_string(),
            reason: err.to_string(),
        })?;
        Self::new(parsed)
    }

    /// Returns the configured HTTP request timeout as a [`Duration`].
    #[must_use]
    pub const fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_seconds)
    }

    /// Sets the HTTP request timeout (rounded down to whole seconds, minimum `1` second if
    /// sub-second non-zero).
    #[must_use]
    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        let secs = timeout.as_secs();
        self.timeout_seconds = if secs == 0 && timeout.subsec_nanos() > 0 {
            1
        } else {
            secs
        };
        self
    }

    /// Validates the configured base URL and timeout.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::InvalidBaseUrl`] or [`ClientError::InvalidConfig`] if invalid.
    pub fn validate(&self) -> Result<(), ClientError> {
        let scheme = self.base_url.scheme();
        if scheme != "http" && scheme != "https" {
            return Err(ClientError::InvalidBaseUrl {
                url: self.base_url.to_string(),
                reason: format!("unsupported scheme `{scheme}`; expected `http` or `https`"),
            });
        }
        if self.base_url.host_str().is_none() {
            return Err(ClientError::InvalidBaseUrl {
                url: self.base_url.to_string(),
                reason: "URL must include a host".to_string(),
            });
        }
        if self.timeout_seconds == 0 {
            return Err(ClientError::InvalidConfig {
                message: "timeout_seconds must be greater than zero".to_string(),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use tempfile::TempDir;

    #[googletest::test]
    fn reject_invalid_url_scheme_and_zero_timeout() -> Result<(), Box<dyn std::error::Error>> {
        assert_that!(
            RemoteCacheConfig::from_url("ftp://example.com"),
            err(pat!(ClientError::InvalidBaseUrl { .. }))
        );
        let zero =
            RemoteCacheConfig::from_url("http://127.0.0.1:18742")?.with_timeout(Duration::ZERO);
        assert_that!(
            zero.validate(),
            err(pat!(ClientError::InvalidConfig { .. }))
        );
        Ok(())
    }

    #[googletest::test]
    fn load_client_config_from_json_file_succeeds() -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let cfg_path = dir.path().join(RemoteCacheConfig::FILE_NAME);
        fs::write(
            &cfg_path,
            r#"{"base_url": "http://127.0.0.1:18742", "timeout_seconds": 30}"#,
        )?;

        let cfg = RemoteCacheConfig::from_path(&cfg_path)?;
        assert_that!(cfg.timeout(), eq(Duration::from_secs(30)));
        assert_that!(RemoteCacheConfig::config_file_path(), eq("client.json"));
        Ok(())
    }
}
