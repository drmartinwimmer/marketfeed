use crate::error::CliError;
use chrono::NaiveDate;
use clap::{Args, Subcommand, ValueEnum};
use marketfeed::coinmarketcap::{
    CoinmarketcapClient, CoinmarketcapError, CoinmarketcapQuotesRequest,
    CoinmarketcapQuotesResponse,
};
use marketfeed::investing::InvestingCsvReader;
use marketfeed::marketstack::{
    MarketstackClient, MarketstackEodEntry, MarketstackEodRequest, MarketstackError,
};
use marketfeed::oxr::{
    OxrAlternativeMode, OxrClient, OxrError, OxrHistoricalRequest, OxrLatestRequest, OxrRates,
};
use marketfeed::pagination::{PageLimit, SortOrder};
use marketfeed::secrets::MarketfeedSecrets;
use marketfeed::xetra::XetraCsvReader;
use std::num::NonZero;
use std::path::PathBuf;

pub(crate) trait MarketstackBackend {
    fn eod(
        &self,
        request: &MarketstackEodRequest,
    ) -> Result<Vec<MarketstackEodEntry>, MarketstackError>;
}

impl MarketstackBackend for MarketstackClient {
    fn eod(
        &self,
        request: &MarketstackEodRequest,
    ) -> Result<Vec<MarketstackEodEntry>, MarketstackError> {
        MarketstackClient::eod(self, request)
    }
}

pub(crate) trait CoinmarketcapBackend {
    fn quotes_latest(
        &self,
        request: &CoinmarketcapQuotesRequest,
    ) -> Result<CoinmarketcapQuotesResponse, CoinmarketcapError>;
}

impl CoinmarketcapBackend for CoinmarketcapClient {
    fn quotes_latest(
        &self,
        request: &CoinmarketcapQuotesRequest,
    ) -> Result<CoinmarketcapQuotesResponse, CoinmarketcapError> {
        CoinmarketcapClient::quotes_latest(self, request)
    }
}

pub(crate) trait OxrBackend {
    fn latest(&self, request: &OxrLatestRequest) -> Result<OxrRates, OxrError>;
    fn historical(&self, request: &OxrHistoricalRequest) -> Result<OxrRates, OxrError>;
}

impl OxrBackend for OxrClient {
    fn latest(&self, request: &OxrLatestRequest) -> Result<OxrRates, OxrError> {
        OxrClient::latest(self, request)
    }

    fn historical(&self, request: &OxrHistoricalRequest) -> Result<OxrRates, OxrError> {
        OxrClient::historical(self, request)
    }
}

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

/// Actions supported by the `marketstack` subcommand.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum MarketstackAction {
    /// Query end-of-day (`/v2/eod`) stock data.
    Eod(MarketstackEodCommand),
}

impl MarketstackAction {
    pub(crate) fn run(
        self,
        secrets: &MarketfeedSecrets,
        compact: bool,
    ) -> Result<String, CliError> {
        match self {
            Self::Eod(cmd) => cmd.run(secrets, compact),
        }
    }
}

/// CLI arguments for `marketfeed marketstack eod`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct MarketstackEodCommand {
    /// Comma-separated ticker symbols to query (e.g. `AAPL,MSFT`).
    #[arg(long, value_delimiter = ',', required = true)]
    symbols: Vec<String>,

    /// Inclusive start date (`YYYY-MM-DD`).
    #[arg(long)]
    date_from: Option<NaiveDate>,

    /// Inclusive end date (`YYYY-MM-DD`).
    #[arg(long)]
    date_to: Option<NaiveDate>,

    /// Exchange MIC or code filter (e.g. `XNAS`).
    #[arg(long)]
    exchange: Option<String>,

    /// Sort order (`asc` or `desc`).
    #[arg(long)]
    sort: Option<CliSortOrder>,

    /// Fetch a single page with at most `N` items.
    #[arg(long, conflicts_with_all = ["limit_pages", "all_pages"])]
    limit_items: Option<NonZero<u16>>,

    /// Fetch up to `N` pages and concatenate all returned items.
    #[arg(long, conflicts_with_all = ["limit_items", "all_pages"])]
    limit_pages: Option<NonZero<u8>>,

    /// Fetch all available pages up to the safety ceiling.
    #[arg(long, conflicts_with_all = ["limit_items", "limit_pages"])]
    all_pages: bool,

    /// Override the maximum number of pages fetched when `--all-pages` is enabled (default: 100).
    #[arg(long, requires = "all_pages")]
    all_pages_ceiling: Option<NonZero<u16>>,
}

impl MarketstackEodCommand {
    fn run(self, secrets: &MarketfeedSecrets, compact: bool) -> Result<String, CliError> {
        let key = secrets
            .marketstack_access_key
            .as_deref()
            .filter(|k| !k.trim().is_empty())
            .ok_or(MarketstackError::MissingAccessKey)?;
        let mut client = MarketstackClient::new(key)?;
        if let Some(ceiling) = self.all_pages_ceiling {
            client = client.with_all_pages_ceiling(ceiling);
        }
        self.run_with_backend(&client, compact)
    }

    pub(crate) fn run_with_backend(
        self,
        backend: &impl MarketstackBackend,
        compact: bool,
    ) -> Result<String, CliError> {
        let mut request = MarketstackEodRequest::new(self.symbols);
        if self.all_pages {
            request = request.with_limit(PageLimit::All);
        } else if let Some(pages) = self.limit_pages {
            request = request.with_limit(PageLimit::Pages(pages));
        } else if let Some(items) = self.limit_items {
            request = request.with_limit(PageLimit::Items(items));
        }
        if let Some(sort) = self.sort {
            request = request.with_sort(SortOrder::from(sort));
        }
        if let Some(date_from) = self.date_from {
            request = request.with_date_from(date_from);
        }
        if let Some(date_to) = self.date_to {
            request = request.with_date_to(date_to);
        }
        if let Some(exchange) = self.exchange {
            request = request.with_exchange(exchange);
        }

        let entries = backend.eod(&request)?;
        JsonOutput::encode(&entries, compact)
    }
}

/// Actions supported by the `coinmarketcap` subcommand.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum CoinmarketcapAction {
    /// Query latest cryptocurrency quotes (`/v2/cryptocurrency/quotes/latest`).
    Quotes(CoinmarketcapQuotesCommand),
}

impl CoinmarketcapAction {
    pub(crate) fn run(
        self,
        secrets: &MarketfeedSecrets,
        compact: bool,
    ) -> Result<String, CliError> {
        match self {
            Self::Quotes(cmd) => cmd.run(secrets, compact),
        }
    }
}

/// CLI arguments for `marketfeed coinmarketcap quotes`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct CoinmarketcapQuotesCommand {
    /// Comma-separated cryptocurrency symbols to query (e.g. `BTC,ETH`).
    #[arg(long, value_delimiter = ',', required = true)]
    symbols: Vec<String>,

    /// Optional comma-separated target currencies (e.g. `USD,EUR`).
    #[arg(long, value_delimiter = ',')]
    convert: Vec<String>,
}

impl CoinmarketcapQuotesCommand {
    fn run(self, secrets: &MarketfeedSecrets, compact: bool) -> Result<String, CliError> {
        let key = secrets
            .coinmarketcap_api_key
            .as_deref()
            .filter(|k| !k.trim().is_empty())
            .ok_or(CoinmarketcapError::MissingApiKey)?;
        let client = CoinmarketcapClient::new(key)?;
        self.run_with_backend(&client, compact)
    }

    pub(crate) fn run_with_backend(
        self,
        backend: &impl CoinmarketcapBackend,
        compact: bool,
    ) -> Result<String, CliError> {
        let mut request = CoinmarketcapQuotesRequest::new(self.symbols);
        if !self.convert.is_empty() {
            request = request.with_convert(self.convert);
        }

        let response = backend.quotes_latest(&request)?;
        JsonOutput::encode(&response, compact)
    }
}

/// Actions supported by the `oxr` subcommand.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum OxrAction {
    /// Query latest currency exchange rates (`/api/latest.json`).
    Latest(OxrLatestCommand),
    /// Query historical currency exchange rates (`/api/historical/{date}.json`).
    Historical(OxrHistoricalCommand),
}

impl OxrAction {
    pub(crate) fn run(
        self,
        secrets: &MarketfeedSecrets,
        compact: bool,
    ) -> Result<String, CliError> {
        match self {
            Self::Latest(cmd) => cmd.run(secrets, compact),
            Self::Historical(cmd) => cmd.run(secrets, compact),
        }
    }
}

/// CLI arguments for `marketfeed oxr latest`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct OxrLatestCommand {
    /// Optional base currency code (e.g. `USD`).
    #[arg(long)]
    base: Option<String>,

    /// Optional comma-separated currency symbols to filter (e.g. `EUR,GBP,JPY`).
    #[arg(long, value_delimiter = ',')]
    symbols: Vec<String>,

    /// Exclude alternative currencies (`show_alternative=false`).
    #[arg(long)]
    standard_only: bool,
}

impl OxrLatestCommand {
    fn run(self, secrets: &MarketfeedSecrets, compact: bool) -> Result<String, CliError> {
        let app_id = secrets
            .oxr_app_id
            .as_deref()
            .filter(|k| !k.trim().is_empty())
            .ok_or(OxrError::MissingAppId)?;
        let client = OxrClient::new(app_id)?;
        self.run_with_backend(&client, compact)
    }

    pub(crate) fn run_with_backend(
        self,
        backend: &impl OxrBackend,
        compact: bool,
    ) -> Result<String, CliError> {
        let alternative = if self.standard_only {
            OxrAlternativeMode::StandardOnly
        } else {
            OxrAlternativeMode::IncludeAlternative
        };

        let mut request = OxrLatestRequest::new().with_alternative(alternative);
        if let Some(base) = self.base {
            request = request.with_base(base);
        }
        if !self.symbols.is_empty() {
            request = request.with_symbols(self.symbols);
        }

        let rates = backend.latest(&request)?;
        JsonOutput::encode(&rates, compact)
    }
}

/// CLI arguments for `marketfeed oxr historical`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct OxrHistoricalCommand {
    /// Historical date to query (`YYYY-MM-DD`).
    #[arg(long)]
    date: NaiveDate,

    /// Optional base currency code (e.g. `USD`).
    #[arg(long)]
    base: Option<String>,

    /// Optional comma-separated currency symbols to filter (e.g. `EUR,GBP,JPY`).
    #[arg(long, value_delimiter = ',')]
    symbols: Vec<String>,

    /// Exclude alternative currencies (`show_alternative=false`).
    #[arg(long)]
    standard_only: bool,
}

impl OxrHistoricalCommand {
    fn run(self, secrets: &MarketfeedSecrets, compact: bool) -> Result<String, CliError> {
        let app_id = secrets
            .oxr_app_id
            .as_deref()
            .filter(|k| !k.trim().is_empty())
            .ok_or(OxrError::MissingAppId)?;
        let client = OxrClient::new(app_id)?;
        self.run_with_backend(&client, compact)
    }

    pub(crate) fn run_with_backend(
        self,
        backend: &impl OxrBackend,
        compact: bool,
    ) -> Result<String, CliError> {
        let alternative = if self.standard_only {
            OxrAlternativeMode::StandardOnly
        } else {
            OxrAlternativeMode::IncludeAlternative
        };

        let mut request = OxrHistoricalRequest::new(self.date).with_alternative(alternative);
        if let Some(base) = self.base {
            request = request.with_base(base);
        }
        if !self.symbols.is_empty() {
            request = request.with_symbols(self.symbols);
        }

        let rates = backend.historical(&request)?;
        JsonOutput::encode(&rates, compact)
    }
}

/// Actions supported by the `xetra` subcommand.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum XetraAction {
    /// Parse a local Xetra CSV file and output JSON.
    Parse(XetraParseCommand),
}

impl XetraAction {
    pub(crate) fn run(self, compact: bool) -> Result<String, CliError> {
        match self {
            Self::Parse(cmd) => cmd.run(compact),
        }
    }
}

/// CLI arguments for `marketfeed xetra parse`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct XetraParseCommand {
    /// Path to the Xetra CSV file to parse.
    #[arg(long)]
    file: PathBuf,
}

impl XetraParseCommand {
    fn run(self, compact: bool) -> Result<String, CliError> {
        let entries = XetraCsvReader::read_path(&self.file)?;
        JsonOutput::encode(&entries, compact)
    }
}

/// Actions supported by the `investing` subcommand.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum InvestingAction {
    /// Parse a local Investing.com CSV file and output JSON.
    Parse(InvestingParseCommand),
}

impl InvestingAction {
    pub(crate) fn run(self, compact: bool) -> Result<String, CliError> {
        match self {
            Self::Parse(cmd) => cmd.run(compact),
        }
    }
}

/// CLI arguments for `marketfeed investing parse`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct InvestingParseCommand {
    /// Path to the Investing.com CSV file to parse.
    #[arg(long)]
    file: PathBuf,
}

impl InvestingParseCommand {
    fn run(self, compact: bool) -> Result<String, CliError> {
        let entries = InvestingCsvReader::read_path(&self.file)?;
        JsonOutput::encode(&entries, compact)
    }
}

/// Helper formatting serializable command outputs as pretty or compact JSON.
pub(crate) struct JsonOutput;

impl JsonOutput {
    pub(crate) fn encode<T: serde::Serialize>(
        value: &T,
        compact: bool,
    ) -> Result<String, CliError> {
        if compact {
            Ok(serde_json::to_string(value)?)
        } else {
            Ok(serde_json::to_string_pretty(value)?)
        }
    }
}
