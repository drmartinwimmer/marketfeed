#[cfg(feature = "cache")]
pub(crate) mod cache;
pub(crate) mod live;
pub(crate) mod parse;
#[cfg(feature = "series")]
pub(crate) mod series;
#[cfg(feature = "series")]
pub(crate) mod validate;

use crate::command::{MarketfeedCommand, ResourceOverrides, TopLevelCommand};
use crate::error::{CliError, CliOutput};
#[cfg(feature = "cache")]
use chrono::NaiveDate;
use marketfeed::secrets::MarketfeedSecrets;
#[cfg(feature = "cache")]
use marketfeed_cache::{CacheConfig, DateRange, SqliteCache};
#[cfg(feature = "series")]
use marketfeed_series::SeriesConfig;
#[cfg(feature = "cache")]
use std::fs;
#[cfg(feature = "cache")]
use std::path::Path;

/// Executes a parsed [`MarketfeedCommand`] and returns its JSON payload and exit outcome.
pub(crate) fn run(cmd: MarketfeedCommand) -> Result<CliOutput, CliError> {
    let Some(subcommand) = cmd.subcommand else {
        return Ok(CliOutput::empty_success());
    };
    match subcommand {
        TopLevelCommand::Live { provider } => {
            let secrets = load_secrets(&cmd.overrides)?;
            Ok(CliOutput::success(live::run(
                provider,
                &secrets,
                cmd.compact,
            )?))
        }
        TopLevelCommand::Parse { source } => {
            Ok(CliOutput::success(parse::run(source, cmd.compact)?))
        }
        #[cfg(feature = "cache")]
        TopLevelCommand::Cache { action } => Ok(CliOutput::success(cache::run(
            action,
            &cmd.overrides,
            cmd.compact,
        )?)),
        #[cfg(feature = "series")]
        TopLevelCommand::Series { action } => Ok(CliOutput::success(series::run(
            action,
            &cmd.overrides,
            cmd.compact,
        )?)),
        #[cfg(feature = "series")]
        TopLevelCommand::Validate(args) => args.run(&cmd.overrides, cmd.compact),
    }
}

pub(crate) fn load_secrets(overrides: &ResourceOverrides) -> Result<MarketfeedSecrets, CliError> {
    match overrides.secrets_file.as_deref() {
        Some(path) => Ok(MarketfeedSecrets::from_path(path)?),
        None => Ok(MarketfeedSecrets::from_default_path()?),
    }
}

#[cfg(feature = "cache")]
pub(crate) fn open_cache(overrides: &ResourceOverrides) -> Result<SqliteCache, CliError> {
    let config = match overrides.cache_config.as_deref() {
        Some(path) => CacheConfig::from_path(path)?,
        None => CacheConfig::from_default_path()?,
    };
    match overrides.cache_db.as_deref() {
        Some(path) => Ok(SqliteCache::open(path, config)?),
        None => Ok(SqliteCache::open_default(config)?),
    }
}

#[cfg(feature = "series")]
pub(crate) fn load_series_config(overrides: &ResourceOverrides) -> Result<SeriesConfig, CliError> {
    match overrides.series_config.as_deref() {
        Some(path) => Ok(SeriesConfig::from_path(path)?),
        None => Ok(SeriesConfig::from_default_path()?),
    }
}

#[cfg(feature = "cache")]
pub(crate) fn optional_date_range(
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> Result<Option<DateRange>, CliError> {
    match (from, to) {
        (Some(start), Some(end)) => Ok(Some(DateRange::new(start, end)?)),
        (None, None) => Ok(None),
        _ => Err(CliError::IncompleteDateRange),
    }
}

#[cfg(feature = "cache")]
pub(crate) fn read_file_to_string(path: &Path) -> Result<String, CliError> {
    fs::read_to_string(path).map_err(|source| CliError::IoPath {
        path: path.to_path_buf(),
        source,
    })
}
