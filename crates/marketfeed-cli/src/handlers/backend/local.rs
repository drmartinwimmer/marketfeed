use crate::command::ResourceOverrides;
use crate::error::CliError;
use chrono::Utc;
use marketfeed::coinmarketcap::{CoinmarketcapClient, CoinmarketcapError};
use marketfeed::marketstack::{MarketstackClient, MarketstackError};
use marketfeed::oxr::{OxrClient, OxrError};
use marketfeed::secrets::MarketfeedSecrets;
use marketfeed_cache::{CacheConfig, DateRange, RefreshMode, SqliteCache, UpdateReport};
use std::path::PathBuf;

/// Local embedded SQLite cache backend with lazily loaded upstream provider credentials.
#[derive(Debug)]
pub(super) struct LocalBackend {
    pub(super) cache: SqliteCache,
    secrets_file: Option<PathBuf>,
    secrets: Option<MarketfeedSecrets>,
}

impl LocalBackend {
    pub(super) fn open(overrides: &ResourceOverrides) -> Result<Self, CliError> {
        let config = match overrides.cache_config.as_deref() {
            Some(path) => CacheConfig::from_path(path)?,
            None => CacheConfig::from_default_path()?,
        };
        let cache = match overrides.cache_db.as_deref() {
            Some(path) => SqliteCache::open(path, config)?,
            None => SqliteCache::open_default(config)?,
        };
        Ok(Self {
            cache,
            secrets_file: overrides.secrets_file.clone(),
            secrets: None,
        })
    }

    fn secrets(&mut self) -> Result<&MarketfeedSecrets, CliError> {
        match self.secrets {
            Some(ref secrets) => Ok(secrets),
            None => {
                let loaded = match self.secrets_file.as_deref() {
                    Some(path) => MarketfeedSecrets::from_path(path)?,
                    None => MarketfeedSecrets::from_default_path()?,
                };
                Ok(self.secrets.insert(loaded))
            }
        }
    }

    fn marketstack_client(&mut self) -> Result<MarketstackClient, CliError> {
        let key = self
            .secrets()?
            .marketstack_access_key
            .as_deref()
            .filter(|k| !k.trim().is_empty())
            .ok_or(MarketstackError::MissingAccessKey)?;
        Ok(MarketstackClient::new(key)?)
    }

    fn coinmarketcap_client(&mut self) -> Result<CoinmarketcapClient, CliError> {
        let key = self
            .secrets()?
            .coinmarketcap_api_key
            .as_deref()
            .filter(|k| !k.trim().is_empty())
            .ok_or(CoinmarketcapError::MissingApiKey)?;
        Ok(CoinmarketcapClient::new(key)?)
    }

    fn oxr_client(&mut self) -> Result<OxrClient, CliError> {
        let app_id = self
            .secrets()?
            .oxr_app_id
            .as_deref()
            .filter(|k| !k.trim().is_empty())
            .ok_or(OxrError::MissingAppId)?;
        Ok(OxrClient::new(app_id)?)
    }

    pub(super) fn update_marketstack_recent(
        &mut self,
        symbols: &[String],
        mode: RefreshMode,
    ) -> Result<UpdateReport, CliError> {
        let client = self.marketstack_client()?;
        Ok(self
            .cache
            .update_marketstack_recent(&client, symbols, mode, Utc::now())?)
    }

    pub(super) fn update_marketstack_history(
        &mut self,
        symbol: &str,
        range: Option<DateRange>,
        mode: RefreshMode,
    ) -> Result<UpdateReport, CliError> {
        let client = self.marketstack_client()?;
        Ok(self
            .cache
            .update_marketstack_history(&client, symbol, range, mode, Utc::now())?)
    }

    pub(super) fn update_coinmarketcap(
        &mut self,
        symbols: &[String],
        convert: &[String],
        mode: RefreshMode,
    ) -> Result<UpdateReport, CliError> {
        let client = self.coinmarketcap_client()?;
        Ok(self
            .cache
            .update_coinmarketcap(&client, symbols, convert, mode, Utc::now())?)
    }

    pub(super) fn update_oxr_latest(
        &mut self,
        base: &str,
        mode: RefreshMode,
    ) -> Result<UpdateReport, CliError> {
        let client = self.oxr_client()?;
        Ok(self
            .cache
            .update_oxr_latest(&client, base, mode, Utc::now())?)
    }

    pub(super) fn update_oxr_historical(
        &mut self,
        base: &str,
        range: DateRange,
        mode: RefreshMode,
    ) -> Result<UpdateReport, CliError> {
        let client = self.oxr_client()?;
        Ok(self
            .cache
            .update_oxr_historical(&client, base, range, mode, Utc::now())?)
    }
}
