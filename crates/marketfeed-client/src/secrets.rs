use crate::error::ClientError;
use api_manifest::ConfigFile;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Authentication secrets for [`crate::RemoteCache`] write operations.
///
/// Shares the standard `secrets.json` file convention with [`marketfeed::secrets::MarketfeedSecrets`]
/// while decoding only client-owned fields so provider API keys and server write tokens remain
/// cleanly decoupled across crate boundaries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ConfigFile)]
#[config_file("secrets.json")]
#[serde(default)]
pub struct ClientSecrets {
    /// Optional bearer token authorizing mutating write endpoints on `marketfeed-server`.
    pub server_write_token: Option<String>,
}

impl ClientSecrets {
    /// Standard secrets file name searched inside configuration directories (`"secrets.json"`).
    pub const FILE_NAME: &'static str = "secrets.json";

    /// Loads client secrets from the default path in the user's configuration directory
    /// (`<config_dir>/marketfeed/secrets.json`), returning [`Self::default()`] if the file does
    /// not exist.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::DefaultDirUnavailable`] if the configuration directory cannot be
    /// determined, or [`ClientError::Io`] / [`ClientError::JsonFile`] if an existing file cannot
    /// be read or parsed.
    pub fn from_default_path() -> Result<Self, ClientError> {
        Self::resolve_with_fallback(None, Self::default_config_dir)
    }

    /// Searches `config_dir` for [`Self::FILE_NAME`] (`<config_dir>/secrets.json`) first, taking
    /// precedence over the default `marketfeed` configuration directory if a file exists there,
    /// and falling back to [`Self::from_default_path()`] otherwise.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError`] if an existing secrets file cannot be read or parsed, or if the
    /// fallback default directory cannot be determined when `config_dir` contains no secrets file.
    pub fn from_search_path(config_dir: &Path) -> Result<Self, ClientError> {
        Self::resolve_with_fallback(Some(config_dir), Self::default_config_dir)
    }

    /// Loads client secrets from an explicit JSON file path.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Io`] if the file cannot be read or [`ClientError::JsonFile`] if its
    /// contents are not valid JSON.
    pub fn from_path(path: &Path) -> Result<Self, ClientError> {
        let content = fs::read_to_string(path).map_err(|source| ClientError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        serde_json::from_str(&content).map_err(|source| ClientError::JsonFile {
            path: path.to_path_buf(),
            source,
        })
    }

    /// Constructs [`ClientSecrets`] from an inline write bearer token (trimming whitespace).
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::EmptyWriteToken`] if `token` is empty or whitespace-only.
    pub fn from_token(token: impl Into<String>) -> Result<Self, ClientError> {
        let trimmed = token.into().trim().to_string();
        if trimmed.is_empty() {
            return Err(ClientError::EmptyWriteToken);
        }
        Ok(Self {
            server_write_token: Some(trimmed),
        })
    }

    /// Reads and trims a raw write bearer token file from `path`.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::Io`] if unreadable or [`ClientError::EmptyWriteToken`] if blank.
    pub fn from_token_file(path: &Path) -> Result<Self, ClientError> {
        let raw = fs::read_to_string(path).map_err(|source| ClientError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_token(raw)
    }

    /// Returns a validated, trimmed write token if configured.
    ///
    /// # Errors
    ///
    /// Returns [`ClientError::EmptyWriteToken`] if `server_write_token` is `Some` but blank.
    pub fn validated_write_token(&self) -> Result<Option<String>, ClientError> {
        match self.server_write_token.as_deref() {
            None => Ok(None),
            Some(token) => {
                let trimmed = token.trim();
                if trimmed.is_empty() {
                    Err(ClientError::EmptyWriteToken)
                } else {
                    Ok(Some(trimmed.to_string()))
                }
            }
        }
    }

    fn default_config_dir() -> Result<PathBuf, ClientError> {
        let dirs =
            ProjectDirs::from("", "", "marketfeed").ok_or(ClientError::DefaultDirUnavailable)?;
        Ok(dirs.config_dir().to_path_buf())
    }

    fn resolve_with_fallback<F>(
        search_dir: Option<&Path>,
        default_dir: F,
    ) -> Result<Self, ClientError>
    where
        F: FnOnce() -> Result<PathBuf, ClientError>,
    {
        if let Some(dir) = search_dir {
            let candidate = dir.join(Self::FILE_NAME);
            if candidate.is_file() {
                return Self::from_path(&candidate);
            }
        }

        let fallback = default_dir()?.join(Self::FILE_NAME);
        if fallback.is_file() {
            return Self::from_path(&fallback);
        }

        Ok(Self::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use marketfeed::secrets::MarketfeedSecrets;
    use tempfile::TempDir;

    #[googletest::test]
    fn load_client_and_provider_secrets_from_shared_secrets_json()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let path = dir.path().join(ClientSecrets::FILE_NAME);
        fs::write(
            &path,
            r#"{
                "marketstack_access_key": "ms-key",
                "server_write_token": "write-secret-123"
            }"#,
        )?;

        let client = ClientSecrets::from_path(&path)?;
        assert_that!(
            client.server_write_token.as_deref(),
            some(eq("write-secret-123"))
        );

        let provider = MarketfeedSecrets::from_path(&path)?;
        assert_that!(
            provider.marketstack_access_key.as_deref(),
            some(eq("ms-key"))
        );
        assert_that!(ClientSecrets::config_file_path(), eq("secrets.json"));
        Ok(())
    }

    #[googletest::test]
    fn resolve_client_secrets_prefers_search_dir_and_defaults_when_missing()
    -> Result<(), Box<dyn std::error::Error>> {
        let custom = TempDir::new()?;
        let fallback = TempDir::new()?;
        fs::write(
            fallback.path().join(ClientSecrets::FILE_NAME),
            r#"{"server_write_token": "fallback-token"}"#,
        )?;

        let from_fallback = ClientSecrets::resolve_with_fallback(Some(custom.path()), || {
            Ok(fallback.path().to_path_buf())
        })?;
        assert_that!(
            from_fallback.server_write_token.as_deref(),
            some(eq("fallback-token"))
        );

        fs::write(
            custom.path().join(ClientSecrets::FILE_NAME),
            r#"{"server_write_token": "custom-token"}"#,
        )?;
        let from_custom = ClientSecrets::resolve_with_fallback(Some(custom.path()), || {
            Ok(fallback.path().to_path_buf())
        })?;
        assert_that!(
            from_custom.server_write_token.as_deref(),
            some(eq("custom-token"))
        );

        let empty = TempDir::new()?;
        let missing =
            ClientSecrets::resolve_with_fallback(None, || Ok(empty.path().to_path_buf()))?;
        assert_that!(&missing, eq(&ClientSecrets::default()));

        let token_file = empty.path().join("token.txt");
        fs::write(&token_file, "raw-token-value\n")?;
        let from_file = ClientSecrets::from_token_file(&token_file)?;
        assert_that!(
            from_file.validated_write_token()?.as_deref(),
            some(eq("raw-token-value"))
        );
        assert_that!(
            ClientSecrets::from_token("   "),
            err(pat!(ClientError::EmptyWriteToken))
        );
        Ok(())
    }
}
