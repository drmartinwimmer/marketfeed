#[cfg(feature = "cache")]
pub(crate) mod cache;
pub(crate) mod live;
pub(crate) mod parse;
#[cfg(feature = "series")]
pub(crate) mod series;
#[cfg(feature = "series")]
pub(crate) mod validate;

use crate::error::{CliError, CliOutput};
use crate::handlers;
#[cfg(feature = "cache")]
use cache::CacheCommand;
use clap::{Args, Subcommand};
use live::LiveCommand;
use parse::ParseCommand;
#[cfg(feature = "series")]
use series::SeriesCommand;
use std::path::PathBuf;
#[cfg(feature = "series")]
use validate::ValidateArgs;

/// Optional CLI flag overrides for library default configuration and data paths.
#[derive(Args, Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ResourceOverrides {
    /// Override path to the JSON file containing provider API credentials.
    #[arg(long, global = true)]
    pub(crate) secrets_file: Option<PathBuf>,

    /// Override path to the SQLite cache database file.
    #[cfg(feature = "cache")]
    #[arg(long, global = true)]
    pub(crate) cache_db: Option<PathBuf>,

    /// Override path to the JSON cache policy configuration file.
    #[cfg(feature = "cache")]
    #[arg(long, global = true)]
    pub(crate) cache_config: Option<PathBuf>,

    /// Remote `marketfeed-server` base URL (replaces local SQLite cache access).
    #[cfg(feature = "remote")]
    #[arg(long, global = true)]
    pub(crate) server: Option<String>,

    /// Path to a file containing the write bearer token for remote mutating commands.
    #[cfg(feature = "remote")]
    #[arg(long, global = true)]
    pub(crate) write_token_file: Option<PathBuf>,

    /// Override path to a declarative series JSON file or directory.
    #[cfg(feature = "series")]
    #[arg(long, global = true)]
    pub(crate) series_config: Option<PathBuf>,
}

/// Top-level command-line arguments for the `marketfeed` CLI.
#[derive(Args, Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct MarketfeedCommand {
    /// Optional explicit path overrides for default library locations.
    #[command(flatten)]
    pub(crate) overrides: ResourceOverrides,

    /// Emit compact single-line JSON instead of pretty-printed JSON on `stdout`.
    #[arg(long, global = true)]
    pub(crate) compact: bool,

    /// Subcommand to execute.
    #[command(subcommand)]
    pub(crate) subcommand: Option<TopLevelCommand>,
}

impl MarketfeedCommand {
    /// Executes the parsed CLI command and returns its JSON payload and exit outcome.
    pub(crate) fn run(self) -> Result<CliOutput, CliError> {
        handlers::run(self)
    }
}

/// Top-level subcommands exposed by `marketfeed`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum TopLevelCommand {
    /// Query online market data providers directly over HTTP (bypassing local cache).
    Live {
        #[command(subcommand)]
        provider: LiveCommand,
    },
    /// Parse local exchange CSV export files offline into normalized JSON.
    Parse {
        #[command(subcommand)]
        source: ParseCommand,
    },
    /// Manage the local SQLite cache (updates, read-only queries, imports, and audit).
    #[cfg(feature = "cache")]
    Cache {
        #[command(subcommand)]
        action: CacheCommand,
    },
    /// Query composed time series, point prices, and sync cache from series config.
    #[cfg(feature = "series")]
    Series {
        #[command(subcommand)]
        action: SeriesCommand,
    },
    /// Run pure offline data-quality validation across configured series.
    #[cfg(feature = "series")]
    Validate(ValidateArgs),
}
