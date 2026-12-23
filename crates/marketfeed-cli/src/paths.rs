use crate::error::CliError;
#[cfg(feature = "cache")]
use directories::ProjectDirs;
use marketfeed::secrets::MarketfeedSecrets;
#[cfg(feature = "cache")]
use marketfeed_cache::{CacheConfig, SqliteCache};
#[cfg(feature = "series")]
use marketfeed_series::SeriesConfig;
#[cfg(feature = "cache")]
use std::fs;
#[cfg(feature = "cache")]
use std::path::Path;
use std::path::PathBuf;

/// Explicit-flag-over-XDG-default resource resolver with lazy loading.
#[derive(Debug, Clone, Default)]
pub(crate) struct ResourcePaths {
    pub(crate) secrets_file: Option<PathBuf>,
    #[cfg(feature = "cache")]
    pub(crate) cache_db: Option<PathBuf>,
    #[cfg(feature = "cache")]
    pub(crate) cache_config: Option<PathBuf>,
    #[cfg(feature = "series")]
    pub(crate) series_config: Option<PathBuf>,
}

impl ResourcePaths {
    /// Loads API credentials from `--secrets-file` or `<config_dir>/marketfeed/secrets.json`.
    pub(crate) fn load_secrets(&self) -> Result<MarketfeedSecrets, CliError> {
        match &self.secrets_file {
            Some(path) => Ok(MarketfeedSecrets::from_path(path)?),
            None => Ok(MarketfeedSecrets::from_default_path()?),
        }
    }

    #[cfg(feature = "cache")]
    pub(crate) fn load_cache_config(&self) -> Result<CacheConfig, CliError> {
        if let Some(path) = &self.cache_config {
            return Ok(CacheConfig::from_path(path)?);
        }
        let default_path = Self::default_config_dir()?.join("cache.json");
        if default_path.is_file() {
            return Ok(CacheConfig::from_path(&default_path)?);
        }
        Ok(CacheConfig::default())
    }

    #[cfg(feature = "cache")]
    pub(crate) fn open_cache(&self) -> Result<SqliteCache, CliError> {
        let config = self.load_cache_config()?;
        let db_path = match &self.cache_db {
            Some(path) => path.clone(),
            None => Self::default_data_dir()?.join("cache.sqlite"),
        };
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|source| CliError::IoPath {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        Ok(SqliteCache::open(&db_path, config)?)
    }

    #[cfg(feature = "series")]
    pub(crate) fn load_series_config(&self) -> Result<SeriesConfig, CliError> {
        if let Some(path) = &self.series_config {
            return Ok(SeriesConfig::from_path(path)?);
        }
        let config_dir = Self::default_config_dir()?;
        Ok(SeriesConfig::from_config_dir(&config_dir)?)
    }

    #[cfg(feature = "cache")]
    fn default_config_dir() -> Result<PathBuf, CliError> {
        let dirs =
            ProjectDirs::from("", "", "marketfeed").ok_or(CliError::DefaultDirUnavailable)?;
        Ok(dirs.config_dir().to_path_buf())
    }

    #[cfg(feature = "cache")]
    fn default_data_dir() -> Result<PathBuf, CliError> {
        let dirs =
            ProjectDirs::from("", "", "marketfeed").ok_or(CliError::DefaultDirUnavailable)?;
        Ok(dirs.data_dir().to_path_buf())
    }

    /// Reads UTF-8 text from `path`, wrapping I/O failures with path context.
    #[cfg(feature = "cache")]
    pub(crate) fn read_file_to_string(path: &Path) -> Result<String, CliError> {
        fs::read_to_string(path).map_err(|source| CliError::IoPath {
            path: path.to_path_buf(),
            source,
        })
    }
}
