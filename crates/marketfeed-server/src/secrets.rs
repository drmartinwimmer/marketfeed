use crate::error::ServerError;
use api_manifest::ConfigFile;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// Authentication secrets loaded by `marketfeed-server` from the shared `secrets.json` file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ConfigFile)]
#[config_file("secrets.json")]
#[serde(default)]
pub struct ServerSecrets {
    /// Optional bearer token authorizing mutating write endpoints (`import` and `update`).
    pub server_write_token: Option<String>,
}

impl ServerSecrets {
    /// Standard secrets file name (`"secrets.json"`).
    pub const FILE_NAME: &'static str = "secrets.json";

    /// Loads server secrets from `<config_dir>/marketfeed/secrets.json`, returning
    /// [`Self::default()`] if the file does not exist.
    ///
    /// # Errors
    ///
    /// Returns [`ServerError`] if the configuration directory cannot be determined or if an
    /// existing secrets file cannot be read or parsed.
    pub fn from_default_path() -> Result<Self, ServerError> {
        let dirs =
            ProjectDirs::from("", "", "marketfeed").ok_or(ServerError::DefaultDirUnavailable)?;
        let path = dirs.config_dir().join(Self::FILE_NAME);
        if path.is_file() {
            Self::from_path(&path)
        } else {
            Ok(Self::default())
        }
    }

    /// Loads server secrets from an explicit JSON file path.
    ///
    /// # Errors
    ///
    /// Returns [`ServerError::Io`] if unreadable or [`ServerError::JsonFile`] if malformed JSON.
    pub fn from_path(path: &Path) -> Result<Self, ServerError> {
        let content = fs::read_to_string(path).map_err(|source| ServerError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        serde_json::from_str(&content).map_err(|source| ServerError::JsonFile {
            path: path.to_path_buf(),
            source,
        })
    }
}
