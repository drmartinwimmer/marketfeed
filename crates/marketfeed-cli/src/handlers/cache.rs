use crate::command::ResourceOverrides;
use crate::command::cache::{
    CacheAuditCommand, CacheAuditHistoryCommand, CacheCommand, CacheImportCommand,
    CacheQueryCommand, CacheUpdateCommand,
};
use crate::error::CliError;
use crate::handlers::{load_secrets, open_cache, optional_date_range, read_file_to_string};
use crate::output::encode_json;
use chrono::{DateTime, Utc};
use marketfeed::coinmarketcap::{CoinmarketcapAssetQuote, CoinmarketcapClient, CoinmarketcapError};
use marketfeed::investing::InvestingCsvReader;
use marketfeed::marketstack::{MarketstackClient, MarketstackEodEntry, MarketstackError};
use marketfeed::oxr::{OxrClient, OxrError, OxrRates};
use marketfeed::xetra::XetraCsvReader;
use marketfeed_cache::{
    DateRange, ImportMetadata, MarketfeedCache, OxrEndpointKind, ProviderKind, RefreshMode,
    TimestampRange,
};
use std::path::Path;

pub(crate) fn run(
    action: CacheCommand,
    overrides: &ResourceOverrides,
    compact: bool,
) -> Result<String, CliError> {
    match action {
        CacheCommand::Update { target } => run_update(target, overrides, compact),
        CacheCommand::Query { target } => run_query(target, overrides, compact),
        CacheCommand::Import { target } => run_import(target, overrides, compact),
        CacheCommand::Audit { target } => run_audit(target, overrides, compact),
    }
}

const fn refresh_mode(force: bool) -> RefreshMode {
    if force {
        RefreshMode::Force
    } else {
        RefreshMode::IfStale
    }
}

fn run_update(
    target: CacheUpdateCommand,
    overrides: &ResourceOverrides,
    compact: bool,
) -> Result<String, CliError> {
    let now = Utc::now();
    let secrets = load_secrets(overrides)?;
    let mut cache = open_cache(overrides)?;

    let report = match target {
        CacheUpdateCommand::MarketstackRecent { symbols, force } => {
            let key = secrets
                .marketstack_access_key
                .as_deref()
                .filter(|k| !k.trim().is_empty())
                .ok_or(MarketstackError::MissingAccessKey)?;
            let client = MarketstackClient::new(key)?;
            cache.update_marketstack_recent(&client, &symbols, refresh_mode(force), now)?
        }
        CacheUpdateCommand::MarketstackHistory {
            symbol,
            from,
            to,
            force,
        } => {
            let range = optional_date_range(from, to)?;
            let key = secrets
                .marketstack_access_key
                .as_deref()
                .filter(|k| !k.trim().is_empty())
                .ok_or(MarketstackError::MissingAccessKey)?;
            let client = MarketstackClient::new(key)?;
            cache.update_marketstack_history(&client, &symbol, range, refresh_mode(force), now)?
        }
        CacheUpdateCommand::Coinmarketcap {
            symbols,
            convert,
            force,
        } => {
            let key = secrets
                .coinmarketcap_api_key
                .as_deref()
                .filter(|k| !k.trim().is_empty())
                .ok_or(CoinmarketcapError::MissingApiKey)?;
            let client = CoinmarketcapClient::new(key)?;
            cache.update_coinmarketcap(&client, &symbols, &convert, refresh_mode(force), now)?
        }
        CacheUpdateCommand::OxrLatest { base, force } => {
            let app_id = secrets
                .oxr_app_id
                .as_deref()
                .filter(|k| !k.trim().is_empty())
                .ok_or(OxrError::MissingAppId)?;
            let client = OxrClient::new(app_id)?;
            cache.update_oxr_latest(&client, &base, refresh_mode(force), now)?
        }
        CacheUpdateCommand::OxrHistorical {
            from,
            to,
            base,
            force,
        } => {
            let range = DateRange::new(from, to)?;
            let app_id = secrets
                .oxr_app_id
                .as_deref()
                .filter(|k| !k.trim().is_empty())
                .ok_or(OxrError::MissingAppId)?;
            let client = OxrClient::new(app_id)?;
            cache.update_oxr_historical(&client, &base, range, refresh_mode(force), now)?
        }
    };

    encode_json(&report, compact)
}

fn run_query(
    target: CacheQueryCommand,
    overrides: &ResourceOverrides,
    compact: bool,
) -> Result<String, CliError> {
    let cache = open_cache(overrides)?;
    match target {
        CacheQueryCommand::Marketstack {
            symbol,
            from,
            to,
            as_of,
        } => {
            let range = optional_date_range(from, to)?;
            let res = cache.marketstack_eod(&symbol, range, as_of)?;
            encode_json(&res, compact)
        }
        CacheQueryCommand::Coinmarketcap {
            symbol,
            from,
            to,
            as_of,
        } => {
            let range = match (from, to) {
                (Some(start), Some(end)) => Some(TimestampRange::new(start, end)?),
                (None, None) => None,
                _ => return Err(CliError::IncompleteDateRange),
            };
            let res = cache.coinmarketcap_quotes(&symbol, range, as_of)?;
            encode_json(&res, compact)
        }
        CacheQueryCommand::Oxr {
            base,
            from,
            to,
            as_of,
        } => {
            let range = optional_date_range(from, to)?;
            let res = cache.oxr_rates(&base, range, as_of)?;
            encode_json(&res, compact)
        }
        CacheQueryCommand::Xetra {
            source_key,
            from,
            to,
            as_of,
        } => {
            let range = optional_date_range(from, to)?;
            let res = cache.xetra_entries(&source_key, range, as_of)?;
            encode_json(&res, compact)
        }
        CacheQueryCommand::Investing {
            source_key,
            from,
            to,
            as_of,
        } => {
            let range = optional_date_range(from, to)?;
            let res = cache.investing_entries(&source_key, range, as_of)?;
            encode_json(&res, compact)
        }
    }
}

fn build_import_metadata(
    file: &Path,
    recorded_at: Option<DateTime<Utc>>,
    provenance: Option<String>,
) -> ImportMetadata {
    let label = provenance.unwrap_or_else(|| file.display().to_string());
    ImportMetadata::new(recorded_at.unwrap_or_else(Utc::now)).with_provenance(label)
}

fn run_import(
    target: CacheImportCommand,
    overrides: &ResourceOverrides,
    compact: bool,
) -> Result<String, CliError> {
    let mut cache = open_cache(overrides)?;
    let report = match target {
        CacheImportCommand::Xetra {
            source_key,
            file,
            recorded_at,
            provenance,
        } => {
            let entries = XetraCsvReader::read_path(&file)?;
            let meta = build_import_metadata(&file, recorded_at, provenance);
            cache.import_xetra(&source_key, &entries, &meta)?
        }
        CacheImportCommand::Investing {
            source_key,
            file,
            recorded_at,
            provenance,
        } => {
            let entries = InvestingCsvReader::read_path(&file)?;
            let meta = build_import_metadata(&file, recorded_at, provenance);
            cache.import_investing(&source_key, &entries, &meta)?
        }
        CacheImportCommand::Marketstack {
            file,
            recorded_at,
            provenance,
        } => {
            let raw = read_file_to_string(&file)?;
            let entries: Vec<MarketstackEodEntry> = serde_json::from_str(&raw)?;
            let meta = build_import_metadata(&file, recorded_at, provenance);
            cache.import_marketstack_eod(&entries, &meta)?
        }
        CacheImportCommand::Coinmarketcap {
            file,
            recorded_at,
            provenance,
        } => {
            let raw = read_file_to_string(&file)?;
            let quotes: Vec<CoinmarketcapAssetQuote> = serde_json::from_str(&raw)?;
            let meta = build_import_metadata(&file, recorded_at, provenance);
            cache.import_coinmarketcap_quotes(&quotes, &meta)?
        }
        CacheImportCommand::Oxr {
            endpoint_kind,
            file,
            recorded_at,
            provenance,
        } => {
            let raw = read_file_to_string(&file)?;
            let rates: Vec<OxrRates> = match serde_json::from_str::<Vec<OxrRates>>(&raw) {
                Ok(list) => list,
                Err(_) => vec![serde_json::from_str::<OxrRates>(&raw)?],
            };
            let meta = build_import_metadata(&file, recorded_at, provenance);
            cache.import_oxr_rates(OxrEndpointKind::from(endpoint_kind), &rates, &meta)?
        }
    };
    encode_json(&report, compact)
}

fn run_audit(
    target: CacheAuditCommand,
    overrides: &ResourceOverrides,
    compact: bool,
) -> Result<String, CliError> {
    let cache = open_cache(overrides)?;
    match target {
        CacheAuditCommand::Fetches { provider, limit } => {
            let records = cache.list_fetches(provider.map(ProviderKind::from), limit)?;
            encode_json(&records, compact)
        }
        CacheAuditCommand::Fetch { provider, id } => match ProviderKind::from(provider) {
            ProviderKind::Marketstack => {
                encode_json(&cache.marketstack_observations_for_fetch(id)?, compact)
            }
            ProviderKind::Coinmarketcap => {
                encode_json(&cache.coinmarketcap_observations_for_fetch(id)?, compact)
            }
            ProviderKind::Oxr => encode_json(&cache.oxr_observations_for_fetch(id)?, compact),
            ProviderKind::Xetra => encode_json(&cache.xetra_observations_for_fetch(id)?, compact),
            ProviderKind::Investing => {
                encode_json(&cache.investing_observations_for_fetch(id)?, compact)
            }
        },
        CacheAuditCommand::History { target } => match target {
            CacheAuditHistoryCommand::Marketstack { symbol, date } => {
                let versions = cache.marketstack_observation_history(&symbol, date)?;
                encode_json(&versions, compact)
            }
            CacheAuditHistoryCommand::Coinmarketcap { symbol, date } => {
                let versions = cache.coinmarketcap_observation_history(&symbol, date)?;
                encode_json(&versions, compact)
            }
            CacheAuditHistoryCommand::Oxr { base, date } => {
                let versions = cache.oxr_observation_history(&base, date)?;
                encode_json(&versions, compact)
            }
            CacheAuditHistoryCommand::Xetra { source_key, date } => {
                let versions = cache.xetra_observation_history(&source_key, date)?;
                encode_json(&versions, compact)
            }
            CacheAuditHistoryCommand::Investing { source_key, date } => {
                let versions = cache.investing_observation_history(&source_key, date)?;
                encode_json(&versions, compact)
            }
        },
    }
}
