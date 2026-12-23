use crate::error::CliError;
use crate::paths::ResourcePaths;
use crate::raw::JsonOutput;
use chrono::{DateTime, NaiveDate, Utc};
use clap::{Subcommand, ValueEnum};
use marketfeed::coinmarketcap::{CoinmarketcapAssetQuote, CoinmarketcapClient, CoinmarketcapError};
use marketfeed::investing::InvestingCsvReader;
use marketfeed::marketstack::{MarketstackClient, MarketstackEodEntry, MarketstackError};
use marketfeed::oxr::{OxrClient, OxrError, OxrRates};
use marketfeed::xetra::XetraCsvReader;
use marketfeed_cache::{
    DateRange, ImportMetadata, MarketfeedCache, OxrEndpointKind, ProviderKind, RefreshMode,
    TimestampRange,
};
use std::path::{Path, PathBuf};

/// CLI value enum mapping onto [`ProviderKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum CliProviderKind {
    Marketstack,
    Coinmarketcap,
    Oxr,
    Xetra,
    Investing,
}

impl From<CliProviderKind> for ProviderKind {
    fn from(value: CliProviderKind) -> Self {
        match value {
            CliProviderKind::Marketstack => Self::Marketstack,
            CliProviderKind::Coinmarketcap => Self::Coinmarketcap,
            CliProviderKind::Oxr => Self::Oxr,
            CliProviderKind::Xetra => Self::Xetra,
            CliProviderKind::Investing => Self::Investing,
        }
    }
}

/// CLI value enum mapping onto [`OxrEndpointKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum CliOxrEndpointKind {
    Latest,
    Historical,
}

impl From<CliOxrEndpointKind> for OxrEndpointKind {
    fn from(value: CliOxrEndpointKind) -> Self {
        match value {
            CliOxrEndpointKind::Latest => Self::Latest,
            CliOxrEndpointKind::Historical => Self::Historical,
        }
    }
}

/// Actions under `marketfeed cache`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum CacheAction {
    /// Explicitly update cached provider data from upstream REST APIs.
    Update {
        #[command(subcommand)]
        target: CacheUpdateTarget,
    },
    /// Read-only offline query of cached provider records, coverage, and gaps.
    Query {
        #[command(subcommand)]
        target: CacheQueryTarget,
    },
    /// Idempotent offline import of CSV exports or JSON provider dumps into SQLite.
    Import {
        #[command(subcommand)]
        target: CacheImportTarget,
    },
    /// Read-only offline audit inspection of fetch logs and bitemporal history.
    Audit {
        #[command(subcommand)]
        target: CacheAuditTarget,
    },
}

impl CacheAction {
    pub(crate) fn run(self, paths: &ResourcePaths, compact: bool) -> Result<String, CliError> {
        match self {
            Self::Update { target } => target.run(paths, compact),
            Self::Query { target } => target.run(paths, compact),
            Self::Import { target } => target.run(paths, compact),
            Self::Audit { target } => target.run(paths, compact),
        }
    }
}

/// Targets for `marketfeed cache update`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum CacheUpdateTarget {
    /// Batched single-page Marketstack recent EOD update.
    MarketstackRecent {
        #[arg(long, value_delimiter = ',', required = true)]
        symbols: Vec<String>,
        #[arg(long)]
        force: bool,
    },
    /// Marketstack historical backfill or full-history reload.
    MarketstackHistory {
        #[arg(long)]
        symbol: String,
        #[arg(long)]
        from: Option<NaiveDate>,
        #[arg(long)]
        to: Option<NaiveDate>,
        #[arg(long)]
        force: bool,
    },
    /// Batched CoinMarketCap latest quote snapshot update.
    Coinmarketcap {
        #[arg(long, value_delimiter = ',', required = true)]
        symbols: Vec<String>,
        #[arg(long, value_delimiter = ',')]
        convert: Vec<String>,
        #[arg(long)]
        force: bool,
    },
    /// Unfiltered OpenExchangeRates `/api/latest.json` update.
    OxrLatest {
        #[arg(long, default_value = "USD")]
        base: String,
        #[arg(long)]
        force: bool,
    },
    /// Unfiltered OpenExchangeRates `/api/historical/{date}.json` backfill for a date range.
    OxrHistorical {
        #[arg(long)]
        from: NaiveDate,
        #[arg(long)]
        to: NaiveDate,
        #[arg(long, default_value = "USD")]
        base: String,
        #[arg(long)]
        force: bool,
    },
}

impl CacheUpdateTarget {
    fn run(self, paths: &ResourcePaths, compact: bool) -> Result<String, CliError> {
        let now = Utc::now();
        let secrets = paths.load_secrets()?;
        let mut cache = paths.open_cache()?;

        let report = match self {
            Self::MarketstackRecent { symbols, force } => {
                let key = secrets
                    .marketstack_access_key
                    .as_deref()
                    .filter(|k| !k.trim().is_empty())
                    .ok_or(MarketstackError::MissingAccessKey)?;
                let client = MarketstackClient::new(key)?;
                cache.update_marketstack_recent(&client, &symbols, Self::mode(force), now)?
            }
            Self::MarketstackHistory {
                symbol,
                from,
                to,
                force,
            } => {
                let range = Self::optional_date_range(from, to)?;
                let key = secrets
                    .marketstack_access_key
                    .as_deref()
                    .filter(|k| !k.trim().is_empty())
                    .ok_or(MarketstackError::MissingAccessKey)?;
                let client = MarketstackClient::new(key)?;
                cache.update_marketstack_history(&client, &symbol, range, Self::mode(force), now)?
            }
            Self::Coinmarketcap {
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
                cache.update_coinmarketcap(&client, &symbols, &convert, Self::mode(force), now)?
            }
            Self::OxrLatest { base, force } => {
                let app_id = secrets
                    .oxr_app_id
                    .as_deref()
                    .filter(|k| !k.trim().is_empty())
                    .ok_or(OxrError::MissingAppId)?;
                let client = OxrClient::new(app_id)?;
                cache.update_oxr_latest(&client, &base, Self::mode(force), now)?
            }
            Self::OxrHistorical {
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
                cache.update_oxr_historical(&client, &base, range, Self::mode(force), now)?
            }
        };

        JsonOutput::encode(&report, compact)
    }

    const fn mode(force: bool) -> RefreshMode {
        if force {
            RefreshMode::Force
        } else {
            RefreshMode::IfStale
        }
    }

    pub(crate) fn optional_date_range(
        from: Option<NaiveDate>,
        to: Option<NaiveDate>,
    ) -> Result<Option<DateRange>, CliError> {
        match (from, to) {
            (Some(start), Some(end)) => Ok(Some(DateRange::new(start, end)?)),
            (None, None) => Ok(None),
            _ => Err(CliError::InvalidArgument {
                message: "`--from` and `--to` must be provided together".to_string(),
            }),
        }
    }
}

/// Targets for `marketfeed cache query`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum CacheQueryTarget {
    /// Query cached Marketstack EOD records.
    Marketstack {
        #[arg(long)]
        symbol: String,
        #[arg(long)]
        from: Option<NaiveDate>,
        #[arg(long)]
        to: Option<NaiveDate>,
        #[arg(long)]
        as_of: Option<DateTime<Utc>>,
    },
    /// Query cached CoinMarketCap quote snapshots.
    Coinmarketcap {
        #[arg(long)]
        symbol: String,
        #[arg(long)]
        from: Option<DateTime<Utc>>,
        #[arg(long)]
        to: Option<DateTime<Utc>>,
        #[arg(long)]
        as_of: Option<DateTime<Utc>>,
    },
    /// Query cached OpenExchangeRates snapshots.
    Oxr {
        #[arg(long, default_value = "USD")]
        base: String,
        #[arg(long)]
        from: Option<NaiveDate>,
        #[arg(long)]
        to: Option<NaiveDate>,
        #[arg(long)]
        as_of: Option<DateTime<Utc>>,
    },
    /// Query imported Xetra records.
    Xetra {
        #[arg(long)]
        source_key: String,
        #[arg(long)]
        from: Option<NaiveDate>,
        #[arg(long)]
        to: Option<NaiveDate>,
        #[arg(long)]
        as_of: Option<DateTime<Utc>>,
    },
    /// Query imported Investing.com records.
    Investing {
        #[arg(long)]
        source_key: String,
        #[arg(long)]
        from: Option<NaiveDate>,
        #[arg(long)]
        to: Option<NaiveDate>,
        #[arg(long)]
        as_of: Option<DateTime<Utc>>,
    },
}

impl CacheQueryTarget {
    fn run(self, paths: &ResourcePaths, compact: bool) -> Result<String, CliError> {
        let cache = paths.open_cache()?;
        match self {
            Self::Marketstack {
                symbol,
                from,
                to,
                as_of,
            } => {
                let range = CacheUpdateTarget::optional_date_range(from, to)?;
                let res = cache.marketstack_eod(&symbol, range, as_of)?;
                JsonOutput::encode(&res, compact)
            }
            Self::Coinmarketcap {
                symbol,
                from,
                to,
                as_of,
            } => {
                let range = match (from, to) {
                    (Some(start), Some(end)) => Some(TimestampRange::new(start, end)?),
                    (None, None) => None,
                    _ => {
                        return Err(CliError::InvalidArgument {
                            message: "`--from` and `--to` must be provided together".to_string(),
                        });
                    }
                };
                let res = cache.coinmarketcap_quotes(&symbol, range, as_of)?;
                JsonOutput::encode(&res, compact)
            }
            Self::Oxr {
                base,
                from,
                to,
                as_of,
            } => {
                let range = CacheUpdateTarget::optional_date_range(from, to)?;
                let res = cache.oxr_rates(&base, range, as_of)?;
                JsonOutput::encode(&res, compact)
            }
            Self::Xetra {
                source_key,
                from,
                to,
                as_of,
            } => {
                let range = CacheUpdateTarget::optional_date_range(from, to)?;
                let res = cache.xetra_entries(&source_key, range, as_of)?;
                JsonOutput::encode(&res, compact)
            }
            Self::Investing {
                source_key,
                from,
                to,
                as_of,
            } => {
                let range = CacheUpdateTarget::optional_date_range(from, to)?;
                let res = cache.investing_entries(&source_key, range, as_of)?;
                JsonOutput::encode(&res, compact)
            }
        }
    }
}

/// Targets for `marketfeed cache import`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum CacheImportTarget {
    /// Import a Deutsche Börse / Xetra CSV file under `--source-key`.
    Xetra {
        #[arg(long)]
        source_key: String,
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        recorded_at: Option<DateTime<Utc>>,
        #[arg(long)]
        provenance: Option<String>,
    },
    /// Import an Investing.com CSV file under `--source-key`.
    Investing {
        #[arg(long)]
        source_key: String,
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        recorded_at: Option<DateTime<Utc>>,
        #[arg(long)]
        provenance: Option<String>,
    },
    /// Import a JSON array of `MarketstackEodEntry` records.
    Marketstack {
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        recorded_at: Option<DateTime<Utc>>,
        #[arg(long)]
        provenance: Option<String>,
    },
    /// Import a JSON array of `CoinmarketcapAssetQuote` records.
    Coinmarketcap {
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        recorded_at: Option<DateTime<Utc>>,
        #[arg(long)]
        provenance: Option<String>,
    },
    /// Import a JSON array (or single object) of `OxrRates` snapshots.
    Oxr {
        #[arg(long)]
        endpoint_kind: CliOxrEndpointKind,
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        recorded_at: Option<DateTime<Utc>>,
        #[arg(long)]
        provenance: Option<String>,
    },
}

impl CacheImportTarget {
    fn build_metadata(
        file: &Path,
        recorded_at: Option<DateTime<Utc>>,
        provenance: Option<String>,
    ) -> ImportMetadata {
        let label = provenance.unwrap_or_else(|| file.display().to_string());
        ImportMetadata::new(recorded_at.unwrap_or_else(Utc::now)).with_provenance(label)
    }

    fn run(self, paths: &ResourcePaths, compact: bool) -> Result<String, CliError> {
        let mut cache = paths.open_cache()?;
        let report = match self {
            Self::Xetra {
                source_key,
                file,
                recorded_at,
                provenance,
            } => {
                let entries = XetraCsvReader::read_path(&file)?;
                let meta = Self::build_metadata(&file, recorded_at, provenance);
                cache.import_xetra(&source_key, &entries, &meta)?
            }
            Self::Investing {
                source_key,
                file,
                recorded_at,
                provenance,
            } => {
                let entries = InvestingCsvReader::read_path(&file)?;
                let meta = Self::build_metadata(&file, recorded_at, provenance);
                cache.import_investing(&source_key, &entries, &meta)?
            }
            Self::Marketstack {
                file,
                recorded_at,
                provenance,
            } => {
                let raw = ResourcePaths::read_file_to_string(&file)?;
                let entries: Vec<MarketstackEodEntry> = serde_json::from_str(&raw)?;
                let meta = Self::build_metadata(&file, recorded_at, provenance);
                cache.import_marketstack_eod(&entries, &meta)?
            }
            Self::Coinmarketcap {
                file,
                recorded_at,
                provenance,
            } => {
                let raw = ResourcePaths::read_file_to_string(&file)?;
                let quotes: Vec<CoinmarketcapAssetQuote> = serde_json::from_str(&raw)?;
                let meta = Self::build_metadata(&file, recorded_at, provenance);
                cache.import_coinmarketcap_quotes(&quotes, &meta)?
            }
            Self::Oxr {
                endpoint_kind,
                file,
                recorded_at,
                provenance,
            } => {
                let raw = ResourcePaths::read_file_to_string(&file)?;
                let rates: Vec<OxrRates> = match serde_json::from_str::<Vec<OxrRates>>(&raw) {
                    Ok(list) => list,
                    Err(_) => vec![serde_json::from_str::<OxrRates>(&raw)?],
                };
                let meta = Self::build_metadata(&file, recorded_at, provenance);
                cache.import_oxr_rates(OxrEndpointKind::from(endpoint_kind), &rates, &meta)?
            }
        };
        JsonOutput::encode(&report, compact)
    }
}

/// Targets for `marketfeed cache audit`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum CacheAuditTarget {
    /// List immutable fetch and import audit records, newest first.
    Fetches {
        #[arg(long)]
        provider: Option<CliProviderKind>,
        #[arg(long)]
        limit: Option<u32>,
    },
    /// Inspect all observations linked to a specific `fetch_id`.
    Fetch {
        #[arg(long)]
        provider: CliProviderKind,
        #[arg(long)]
        id: i64,
    },
    /// Inspect full bitemporal version history for a Marketstack `(symbol, date)`.
    History {
        #[command(subcommand)]
        target: CacheAuditHistoryTarget,
    },
}

/// Targets for `marketfeed cache audit history`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum CacheAuditHistoryTarget {
    /// Inspect bitemporal history for a Marketstack `(symbol, date)`.
    Marketstack {
        #[arg(long)]
        symbol: String,
        #[arg(long)]
        date: NaiveDate,
    },
}

impl CacheAuditTarget {
    fn run(self, paths: &ResourcePaths, compact: bool) -> Result<String, CliError> {
        let cache = paths.open_cache()?;
        match self {
            Self::Fetches { provider, limit } => {
                let records = cache.list_fetches(provider.map(ProviderKind::from), limit)?;
                JsonOutput::encode(&records, compact)
            }
            Self::Fetch { provider, id } => match ProviderKind::from(provider) {
                ProviderKind::Marketstack => {
                    JsonOutput::encode(&cache.marketstack_observations_for_fetch(id)?, compact)
                }
                ProviderKind::Coinmarketcap => {
                    JsonOutput::encode(&cache.coinmarketcap_observations_for_fetch(id)?, compact)
                }
                ProviderKind::Oxr => {
                    JsonOutput::encode(&cache.oxr_observations_for_fetch(id)?, compact)
                }
                ProviderKind::Xetra => {
                    JsonOutput::encode(&cache.xetra_observations_for_fetch(id)?, compact)
                }
                ProviderKind::Investing => {
                    JsonOutput::encode(&cache.investing_observations_for_fetch(id)?, compact)
                }
            },
            Self::History { target } => match target {
                CacheAuditHistoryTarget::Marketstack { symbol, date } => {
                    let versions = cache.marketstack_observation_history(&symbol, date)?;
                    JsonOutput::encode(&versions, compact)
                }
            },
        }
    }
}
