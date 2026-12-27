use crate::error::CliError;
use crate::handlers::live as live_handler;
use chrono::NaiveDate;
use clap::{Args, Subcommand, ValueEnum};
use marketfeed::pagination::SortOrder;
use marketfeed::secrets::MarketfeedSecrets;
use std::num::NonZero;

/// CLI sort order flag values mapped onto [`SortOrder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum CliSortOrder {
    /// Sort in ascending chronological order (`ASC`).
    #[value(name = "asc", alias = "ASC")]
    Asc,
    /// Sort in descending chronological order (`DESC`).
    #[value(name = "desc", alias = "DESC")]
    Desc,
}

impl From<CliSortOrder> for SortOrder {
    fn from(value: CliSortOrder) -> Self {
        match value {
            CliSortOrder::Asc => Self::Asc,
            CliSortOrder::Desc => Self::Desc,
        }
    }
}

/// Providers supported under `marketfeed live`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum LiveCommand {
    /// Query live Marketstack end-of-day (`/v2/eod`) data.
    Marketstack(MarketstackLiveArgs),
    /// Query live CoinMarketCap latest cryptocurrency quotes (`/v2/cryptocurrency/quotes/latest`).
    Coinmarketcap(CoinmarketcapLiveArgs),
    /// Query live OpenExchangeRates latest or historical currency exchange rates.
    Oxr(OxrLiveArgs),
}

/// CLI arguments for `marketfeed live marketstack`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct MarketstackLiveArgs {
    /// Comma-separated ticker symbols to query (e.g. `AAPL,MSFT`).
    #[arg(long, alias = "symbol", value_delimiter = ',', required = true)]
    pub(crate) symbols: Vec<String>,

    /// Inclusive start date (`YYYY-MM-DD`).
    #[arg(long)]
    pub(crate) from: Option<NaiveDate>,

    /// Inclusive end date (`YYYY-MM-DD`).
    #[arg(long)]
    pub(crate) to: Option<NaiveDate>,

    /// Exchange MIC or code filter (e.g. `XNAS`).
    #[arg(long)]
    pub(crate) exchange: Option<String>,

    /// Sort order (`asc` or `desc`).
    #[arg(long)]
    pub(crate) sort: Option<CliSortOrder>,

    /// Fetch a single page with at most `N` items.
    #[arg(long, conflicts_with_all = ["limit_pages", "all_pages"])]
    pub(crate) limit_items: Option<NonZero<u16>>,

    /// Fetch up to `N` pages and concatenate all returned items.
    #[arg(long, conflicts_with_all = ["limit_items", "all_pages"])]
    pub(crate) limit_pages: Option<NonZero<u8>>,

    /// Fetch all available pages up to the safety ceiling.
    #[arg(long, conflicts_with_all = ["limit_items", "limit_pages"])]
    pub(crate) all_pages: bool,

    /// Override the maximum number of pages fetched when `--all-pages` is enabled (default: 100).
    #[arg(long, requires = "all_pages")]
    pub(crate) all_pages_ceiling: Option<NonZero<u16>>,
}

impl MarketstackLiveArgs {
    pub(crate) fn run(
        self,
        secrets: &MarketfeedSecrets,
        compact: bool,
    ) -> Result<String, CliError> {
        live_handler::run_marketstack(self, secrets, compact)
    }
}

/// CLI arguments for `marketfeed live coinmarketcap`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct CoinmarketcapLiveArgs {
    /// Comma-separated cryptocurrency symbols to query (e.g. `BTC,ETH`).
    #[arg(long, alias = "symbol", value_delimiter = ',', required = true)]
    pub(crate) symbols: Vec<String>,

    /// Optional comma-separated target currencies (e.g. `USD,EUR`).
    #[arg(long, value_delimiter = ',')]
    pub(crate) convert: Vec<String>,
}

impl CoinmarketcapLiveArgs {
    pub(crate) fn run(
        self,
        secrets: &MarketfeedSecrets,
        compact: bool,
    ) -> Result<String, CliError> {
        live_handler::run_coinmarketcap(self, secrets, compact)
    }
}

/// CLI arguments for `marketfeed live oxr`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct OxrLiveArgs {
    /// Inclusive start date (`YYYY-MM-DD`); fetches latest rates when omitted.
    #[arg(long)]
    pub(crate) from: Option<NaiveDate>,

    /// Inclusive end date (`YYYY-MM-DD`); defaults to `--from` when omitted.
    #[arg(long, requires = "from")]
    pub(crate) to: Option<NaiveDate>,

    /// Optional base currency code (e.g. `USD`).
    #[arg(long)]
    pub(crate) base: Option<String>,

    /// Optional comma-separated currency symbols to filter (e.g. `EUR,GBP,JPY`).
    #[arg(long, value_delimiter = ',')]
    pub(crate) symbols: Vec<String>,

    /// Exclude alternative currencies (`show_alternative=false`).
    #[arg(long)]
    pub(crate) standard_only: bool,

    /// Maximum number of calendar days allowed in a historical `--from`/`--to` range (default: 30).
    #[arg(long, default_value = "30")]
    pub(crate) max_days: NonZero<u32>,
}

impl OxrLiveArgs {
    pub(crate) fn run(
        self,
        secrets: &MarketfeedSecrets,
        compact: bool,
    ) -> Result<String, CliError> {
        live_handler::run_oxr(self, secrets, compact)
    }
}
