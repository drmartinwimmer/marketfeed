use chrono::{DateTime, NaiveDate, Utc};
use clap::{Subcommand, ValueEnum};
use marketfeed_cache::{OxrEndpointKind, ProviderKind};
use std::path::PathBuf;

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
pub(crate) enum CacheCommand {
    /// Explicitly update cached provider data from upstream REST APIs.
    Update {
        #[command(subcommand)]
        target: CacheUpdateCommand,
    },
    /// Read-only offline query of cached provider records, coverage, and gaps.
    Query {
        #[command(subcommand)]
        target: CacheQueryCommand,
    },
    /// Idempotent offline import of CSV exports or JSON provider dumps into SQLite.
    Import {
        #[command(subcommand)]
        target: CacheImportCommand,
    },
    /// Read-only offline audit inspection of fetch logs and bitemporal history.
    Audit {
        #[command(subcommand)]
        target: CacheAuditCommand,
    },
}

/// Targets for `marketfeed cache update`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum CacheUpdateCommand {
    /// Batched single-page Marketstack recent EOD update.
    MarketstackRecent {
        #[arg(long, alias = "symbol", value_delimiter = ',', required = true)]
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
        #[arg(long, alias = "symbol", value_delimiter = ',', required = true)]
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

/// Targets for `marketfeed cache query`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum CacheQueryCommand {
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

/// Targets for `marketfeed cache import`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum CacheImportCommand {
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

/// Targets for `marketfeed cache audit`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum CacheAuditCommand {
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
    /// Inspect full bitemporal observation version history for a provider key and date.
    History {
        #[command(subcommand)]
        target: CacheAuditHistoryCommand,
    },
}

/// Targets for `marketfeed cache audit history`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum CacheAuditHistoryCommand {
    /// Inspect bitemporal history for a Marketstack `(symbol, date)`.
    Marketstack {
        #[arg(long)]
        symbol: String,
        #[arg(long)]
        date: NaiveDate,
    },
    /// Inspect bitemporal history for CoinMarketCap `(symbol, date)` (UTC date).
    Coinmarketcap {
        #[arg(long)]
        symbol: String,
        #[arg(long)]
        date: NaiveDate,
    },
    /// Inspect bitemporal history for OpenExchangeRates `(base, date)`.
    Oxr {
        #[arg(long, default_value = "USD")]
        base: String,
        #[arg(long)]
        date: NaiveDate,
    },
    /// Inspect bitemporal history for Xetra `(source-key, date)`.
    Xetra {
        #[arg(long)]
        source_key: String,
        #[arg(long)]
        date: NaiveDate,
    },
    /// Inspect bitemporal history for Investing.com `(source-key, date)`.
    Investing {
        #[arg(long)]
        source_key: String,
        #[arg(long)]
        date: NaiveDate,
    },
}
