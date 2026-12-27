use crate::command::ResourceOverrides;
use crate::error::CliError;
use crate::handlers::series as series_handler;
use chrono::{DateTime, NaiveDate, Utc};
use clap::{Args, Subcommand, ValueEnum};
use marketfeed_series::{AdjustmentMode, Granularity, ResampleAnchor, SeriesTrack};

/// CLI value enum mapping onto [`SeriesTrack`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub(crate) enum CliSeriesTrack {
    #[default]
    Day,
    Dividend,
    Split,
    Adjustment,
}

impl From<CliSeriesTrack> for SeriesTrack {
    fn from(value: CliSeriesTrack) -> Self {
        match value {
            CliSeriesTrack::Day => Self::Day,
            CliSeriesTrack::Dividend => Self::Dividend,
            CliSeriesTrack::Split => Self::Split,
            CliSeriesTrack::Adjustment => Self::Adjustment,
        }
    }
}

/// CLI value enum mapping onto [`AdjustmentMode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub(crate) enum CliAdjustmentMode {
    #[default]
    Raw,
    SplitAdjusted,
    TotalReturn,
}

impl From<CliAdjustmentMode> for AdjustmentMode {
    fn from(value: CliAdjustmentMode) -> Self {
        match value {
            CliAdjustmentMode::Raw => Self::Raw,
            CliAdjustmentMode::SplitAdjusted => Self::SplitAdjusted,
            CliAdjustmentMode::TotalReturn => Self::TotalReturn,
        }
    }
}

/// CLI value enum mapping onto [`Granularity`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub(crate) enum CliGranularity {
    #[default]
    Day,
    Week,
    Month,
    Year,
}

impl From<CliGranularity> for Granularity {
    fn from(value: CliGranularity) -> Self {
        match value {
            CliGranularity::Day => Self::Day,
            CliGranularity::Week => Self::Week,
            CliGranularity::Month => Self::Month,
            CliGranularity::Year => Self::Year,
        }
    }
}

/// CLI value enum mapping onto [`ResampleAnchor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub(crate) enum CliResampleAnchor {
    First,
    #[default]
    Last,
}

impl From<CliResampleAnchor> for ResampleAnchor {
    fn from(value: CliResampleAnchor) -> Self {
        match value {
            CliResampleAnchor::First => Self::First,
            CliResampleAnchor::Last => Self::Last,
        }
    }
}

/// Online providers selectable via `series update --providers`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub(crate) enum OnlineProvider {
    Marketstack,
    Coinmarketcap,
    Oxr,
}

/// Actions under `marketfeed series`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum SeriesCommand {
    /// List configured symbols, bases, aliases, and declared tracks (offline, no SQLite).
    List,
    /// Query a composed time-series track offline.
    Query(SeriesQueryArgs),
    /// Resolve a nearest-date single-point price offline.
    Price(SeriesPriceArgs),
    /// Derive a `CacheUpdatePlan` from series config and run explicit cache updates.
    Update(SeriesUpdateArgs),
}

/// CLI arguments for `marketfeed series query`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeriesQueryArgs {
    /// Canonical symbol or alias to query.
    pub(crate) symbol: String,
    /// Track to query (`day`, `dividend`, `split`, or `adjustment`).
    #[arg(long, default_value = "day")]
    pub(crate) track: CliSeriesTrack,
    /// Price adjustment mode (`raw`, `split-adjusted`, or `total-return`).
    #[arg(long, default_value = "raw")]
    pub(crate) adjustment: CliAdjustmentMode,
    /// Optional target FX currency symbol for strict exact-date conversion.
    #[arg(long)]
    pub(crate) convert: Option<String>,
    /// Calendar resampling granularity (`day`, `week`, `month`, `year`).
    #[arg(long, default_value = "day")]
    pub(crate) granularity: CliGranularity,
    /// Resampling anchor (`first` or `last`) when granularity is not `day`.
    #[arg(long, default_value = "last")]
    pub(crate) anchor: CliResampleAnchor,
    /// Inclusive start date (`YYYY-MM-DD`).
    #[arg(long)]
    pub(crate) from: Option<NaiveDate>,
    /// Inclusive end date (`YYYY-MM-DD`).
    #[arg(long)]
    pub(crate) to: Option<NaiveDate>,
    /// Optional bitemporal `as-of` UTC timestamp (RFC3339).
    #[arg(long)]
    pub(crate) as_of: Option<DateTime<Utc>>,
}

impl SeriesQueryArgs {
    pub(crate) fn run(
        self,
        overrides: &ResourceOverrides,
        compact: bool,
    ) -> Result<String, CliError> {
        series_handler::run_query(self, overrides, compact)
    }
}

/// CLI arguments for `marketfeed series price`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeriesPriceArgs {
    /// Canonical symbol or alias to look up.
    pub(crate) symbol: String,
    /// Target calendar date (`YYYY-MM-DD`).
    #[arg(long)]
    pub(crate) date: NaiveDate,
    /// Price adjustment mode (`raw`, `split-adjusted`, or `total-return`).
    #[arg(long, default_value = "raw")]
    pub(crate) adjustment: CliAdjustmentMode,
    /// Optional target FX currency symbol.
    #[arg(long)]
    pub(crate) convert: Option<String>,
    /// Optional bitemporal `as-of` UTC timestamp (RFC3339).
    #[arg(long)]
    pub(crate) as_of: Option<DateTime<Utc>>,
}

impl SeriesPriceArgs {
    pub(crate) fn run(
        self,
        overrides: &ResourceOverrides,
        compact: bool,
    ) -> Result<String, CliError> {
        series_handler::run_price(self, overrides, compact)
    }
}

/// CLI arguments for `marketfeed series update`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeriesUpdateArgs {
    /// Optional comma-separated subset of configured symbols to sync.
    #[arg(long, value_delimiter = ',')]
    pub(crate) symbols: Vec<String>,
    /// Optional comma-separated online providers to sync (defaults to all required).
    #[arg(long, value_delimiter = ',')]
    pub(crate) providers: Vec<OnlineProvider>,
    /// Run historical backfills (Marketstack history and OXR historical when `--from`/`--to` set).
    #[arg(long)]
    pub(crate) history: bool,
    /// Optional inclusive start date for historical updates.
    #[arg(long)]
    pub(crate) from: Option<NaiveDate>,
    /// Optional inclusive end date for historical updates.
    #[arg(long)]
    pub(crate) to: Option<NaiveDate>,
    /// Bypass freshness checks (still respecting throttling and backoff).
    #[arg(long)]
    pub(crate) force: bool,
}

impl SeriesUpdateArgs {
    pub(crate) fn run(
        self,
        overrides: &ResourceOverrides,
        compact: bool,
    ) -> Result<String, CliError> {
        series_handler::run_update(self, overrides, compact)
    }
}
