use crate::cache_cmd::CacheUpdateTarget;
use crate::error::{CliError, CliOutcome};
use crate::paths::ResourcePaths;
use crate::raw::JsonOutput;
use chrono::{DateTime, NaiveDate, Utc};
use clap::{Args, Subcommand, ValueEnum};
use marketfeed::coinmarketcap::{CoinmarketcapClient, CoinmarketcapError};
use marketfeed::marketstack::{MarketstackClient, MarketstackError};
use marketfeed::oxr::{OxrClient, OxrError};
use marketfeed::secrets::MarketfeedSecrets;
use marketfeed_cache::{CacheConfig, DateRange, RefreshMode, SqliteCache, UpdateReport};
use marketfeed_series::{
    AdjustmentMode, CacheUpdatePlan, DailySeries, DiagnosticSeverity, EventSeries, Granularity,
    ResampleAnchor, SeriesEngine, SeriesPoint, SeriesTrack,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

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

/// CLI value enum mapping onto [`DiagnosticSeverity`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum CliSeverity {
    Info,
    Warning,
    Error,
}

impl From<CliSeverity> for DiagnosticSeverity {
    fn from(value: CliSeverity) -> Self {
        match value {
            CliSeverity::Info => Self::Info,
            CliSeverity::Warning => Self::Warning,
            CliSeverity::Error => Self::Error,
        }
    }
}

/// Threshold controlling when `marketfeed validate` returns exit code `3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub(crate) enum ValidateFailOn {
    Never,
    Warning,
    #[default]
    Error,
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
pub(crate) enum SeriesAction {
    /// List configured symbols, bases, aliases, and declared tracks (offline, no SQLite).
    List,
    /// Query a composed time-series track offline.
    Query(SeriesQueryCommand),
    /// Resolve a nearest-date single-point price offline.
    Price(SeriesPriceCommand),
    /// Derive a `CacheUpdatePlan` from series config and run explicit cache updates.
    Update(SeriesUpdateCommand),
}

impl SeriesAction {
    pub(crate) fn run(self, paths: &ResourcePaths, compact: bool) -> Result<String, CliError> {
        match self {
            Self::List => Self::run_list(paths, compact),
            Self::Query(cmd) => cmd.run(paths, compact),
            Self::Price(cmd) => cmd.run(paths, compact),
            Self::Update(cmd) => cmd.run(paths, compact),
        }
    }

    fn run_list(paths: &ResourcePaths, compact: bool) -> Result<String, CliError> {
        let config = paths.load_series_config()?;
        let dummy_cache = SqliteCache::open_in_memory(CacheConfig::default())?;
        let engine = SeriesEngine::new(dummy_cache, config)?;
        JsonOutput::encode(&engine.list_symbols(), compact)
    }
}

/// Output envelope for `marketfeed series query`.
#[derive(Debug, Serialize)]
#[serde(tag = "representation", rename_all = "snake_case")]
enum SeriesQueryPayload {
    DenseDaily {
        symbol: String,
        base: String,
        adjustment: AdjustmentMode,
        series: DailySeries,
    },
    Resampled {
        symbol: String,
        base: String,
        adjustment: AdjustmentMode,
        granularity: Granularity,
        anchor: ResampleAnchor,
        points: Vec<SeriesPoint>,
    },
    Events {
        symbol: String,
        track: SeriesTrack,
        series: EventSeries,
    },
}

/// CLI arguments for `marketfeed series query`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeriesQueryCommand {
    /// Canonical symbol or alias to query.
    symbol: String,
    /// Track to query (`day`, `dividend`, `split`, or `adjustment`).
    #[arg(long, default_value = "day")]
    track: CliSeriesTrack,
    /// Price adjustment mode (`raw`, `split-adjusted`, or `total-return`).
    #[arg(long, default_value = "raw")]
    adjustment: CliAdjustmentMode,
    /// Optional target FX currency symbol for strict exact-date conversion.
    #[arg(long)]
    convert: Option<String>,
    /// Calendar resampling granularity (`day`, `week`, `month`, `year`).
    #[arg(long, default_value = "day")]
    granularity: CliGranularity,
    /// Resampling anchor (`first` or `last`) when granularity is not `day`.
    #[arg(long, default_value = "last")]
    anchor: CliResampleAnchor,
    /// Inclusive start date (`YYYY-MM-DD`).
    #[arg(long)]
    from: Option<NaiveDate>,
    /// Inclusive end date (`YYYY-MM-DD`).
    #[arg(long)]
    to: Option<NaiveDate>,
    /// Optional bitemporal `as-of` UTC timestamp (RFC3339).
    #[arg(long)]
    as_of: Option<DateTime<Utc>>,
}

impl SeriesQueryCommand {
    fn run(self, paths: &ResourcePaths, compact: bool) -> Result<String, CliError> {
        let range = CacheUpdateTarget::optional_date_range(self.from, self.to)?;
        let config = paths.load_series_config()?;
        let cache = paths.open_cache()?;
        let engine = SeriesEngine::new(cache, config)?;
        let canonical = engine.canonical_symbol(&self.symbol)?.to_string();
        let track = SeriesTrack::from(self.track);
        let mode = AdjustmentMode::from(self.adjustment);

        let payload = match track {
            SeriesTrack::Day => {
                let series = engine.day_series(
                    &canonical,
                    range,
                    mode,
                    self.convert.as_deref(),
                    self.as_of,
                )?;
                let base = match &self.convert {
                    Some(target) => engine.canonical_symbol(target)?.to_string(),
                    None => engine.symbol_base(&canonical)?.to_string(),
                };
                let granularity = Granularity::from(self.granularity);
                let anchor = ResampleAnchor::from(self.anchor);
                if granularity == Granularity::Day {
                    SeriesQueryPayload::DenseDaily {
                        symbol: canonical,
                        base,
                        adjustment: mode,
                        series,
                    }
                } else {
                    SeriesQueryPayload::Resampled {
                        symbol: canonical,
                        base,
                        adjustment: mode,
                        granularity,
                        anchor,
                        points: series.resample(granularity, anchor),
                    }
                }
            }
            SeriesTrack::Dividend => SeriesQueryPayload::Events {
                symbol: canonical.clone(),
                track,
                series: engine.dividend_series(&canonical, range, self.as_of)?,
            },
            SeriesTrack::Split => SeriesQueryPayload::Events {
                symbol: canonical.clone(),
                track,
                series: engine.split_series(&canonical, range, self.as_of)?,
            },
            SeriesTrack::Adjustment => SeriesQueryPayload::Events {
                symbol: canonical.clone(),
                track,
                series: engine.adjustment_series(&canonical, mode, range, self.as_of)?,
            },
        };

        JsonOutput::encode(&payload, compact)
    }
}

/// CLI arguments for `marketfeed series price`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeriesPriceCommand {
    /// Canonical symbol or alias to look up.
    symbol: String,
    /// Target calendar date (`YYYY-MM-DD`).
    #[arg(long)]
    date: NaiveDate,
    /// Price adjustment mode (`raw`, `split-adjusted`, or `total-return`).
    #[arg(long, default_value = "raw")]
    adjustment: CliAdjustmentMode,
    /// Optional target FX currency symbol.
    #[arg(long)]
    convert: Option<String>,
    /// Optional bitemporal `as-of` UTC timestamp (RFC3339).
    #[arg(long)]
    as_of: Option<DateTime<Utc>>,
}

impl SeriesPriceCommand {
    fn run(self, paths: &ResourcePaths, compact: bool) -> Result<String, CliError> {
        let config = paths.load_series_config()?;
        let cache = paths.open_cache()?;
        let engine = SeriesEngine::new(cache, config)?;
        let resolved = engine.price_near(
            &self.symbol,
            self.date,
            AdjustmentMode::from(self.adjustment),
            self.convert.as_deref(),
            self.as_of,
        )?;
        JsonOutput::encode(&resolved, compact)
    }
}

/// Aggregated JSON output for `marketfeed series update`.
#[derive(Debug, Serialize)]
struct SeriesUpdateOutput {
    plan: CacheUpdatePlan,
    marketstack_recent: Option<UpdateReport>,
    marketstack_history: BTreeMap<String, UpdateReport>,
    coinmarketcap: Vec<UpdateReport>,
    oxr_latest: BTreeMap<String, UpdateReport>,
    oxr_historical: BTreeMap<String, UpdateReport>,
}

/// CLI arguments for `marketfeed series update`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeriesUpdateCommand {
    /// Optional comma-separated subset of configured symbols to sync.
    #[arg(long, value_delimiter = ',')]
    symbols: Vec<String>,
    /// Optional comma-separated online providers to sync (defaults to all required).
    #[arg(long, value_delimiter = ',')]
    providers: Vec<OnlineProvider>,
    /// Run historical backfills (Marketstack history and OXR historical when `--from`/`--to` set).
    #[arg(long)]
    history: bool,
    /// Optional inclusive start date for historical updates.
    #[arg(long)]
    from: Option<NaiveDate>,
    /// Optional inclusive end date for historical updates.
    #[arg(long)]
    to: Option<NaiveDate>,
    /// Bypass freshness checks (still respecting throttling and backoff).
    #[arg(long)]
    force: bool,
}

impl SeriesUpdateCommand {
    fn run(self, paths: &ResourcePaths, compact: bool) -> Result<String, CliError> {
        let range = CacheUpdateTarget::optional_date_range(self.from, self.to)?;
        let config = paths.load_series_config()?;
        let cache = paths.open_cache()?;
        let engine = SeriesEngine::new(cache, config)?;
        let symbol_filter = if self.symbols.is_empty() {
            None
        } else {
            Some(self.symbols.as_slice())
        };
        let plan = engine.plan_cache_updates(symbol_filter)?;
        let mut cache = engine.into_cache();

        let allow_all = self.providers.is_empty();
        let allowed: BTreeSet<OnlineProvider> = self.providers.into_iter().collect();
        let run_ms = (allow_all || allowed.contains(&OnlineProvider::Marketstack))
            && !plan.marketstack_symbols.is_empty();
        let run_cmc = (allow_all || allowed.contains(&OnlineProvider::Coinmarketcap))
            && !plan.coinmarketcap_targets.is_empty();
        let run_oxr =
            (allow_all || allowed.contains(&OnlineProvider::Oxr)) && !plan.oxr_bases.is_empty();

        let mode = if self.force {
            RefreshMode::Force
        } else {
            RefreshMode::IfStale
        };
        let now = Utc::now();

        let secrets = if run_ms || run_cmc || run_oxr {
            paths.load_secrets()?
        } else {
            MarketfeedSecrets::default()
        };

        let mut output = SeriesUpdateOutput {
            plan: plan.clone(),
            marketstack_recent: None,
            marketstack_history: BTreeMap::new(),
            coinmarketcap: Vec::new(),
            oxr_latest: BTreeMap::new(),
            oxr_historical: BTreeMap::new(),
        };

        if run_ms {
            let key = secrets
                .marketstack_access_key
                .as_deref()
                .filter(|k| !k.trim().is_empty())
                .ok_or(MarketstackError::MissingAccessKey)?;
            let client = MarketstackClient::new(key)?;
            let symbols: Vec<String> = plan.marketstack_symbols.iter().cloned().collect();
            if self.history {
                for sym in &symbols {
                    let rep = cache.update_marketstack_history(&client, sym, range, mode, now)?;
                    output.marketstack_history.insert(sym.clone(), rep);
                }
            } else {
                output.marketstack_recent =
                    Some(cache.update_marketstack_recent(&client, &symbols, mode, now)?);
            }
        }

        if run_cmc {
            let key = secrets
                .coinmarketcap_api_key
                .as_deref()
                .filter(|k| !k.trim().is_empty())
                .ok_or(CoinmarketcapError::MissingApiKey)?;
            let client = CoinmarketcapClient::new(key)?;
            let symbols: Vec<String> = plan.coinmarketcap_targets.keys().cloned().collect();
            let converts: BTreeSet<String> = plan
                .coinmarketcap_targets
                .values()
                .flatten()
                .cloned()
                .collect();
            let convert_vec: Vec<String> = converts.into_iter().collect();
            let rep = cache.update_coinmarketcap(&client, &symbols, &convert_vec, mode, now)?;
            output.coinmarketcap.push(rep);
        }

        if run_oxr {
            let app_id = secrets
                .oxr_app_id
                .as_deref()
                .filter(|k| !k.trim().is_empty())
                .ok_or(OxrError::MissingAppId)?;
            let client = OxrClient::new(app_id)?;
            for base in &plan.oxr_bases {
                if self.history {
                    let hist_range = range.ok_or_else(|| CliError::InvalidArgument {
                        message: "OXR historical update requires `--from` and `--to`".to_string(),
                    })?;
                    let rep = Self::run_oxr_hist(&mut cache, &client, base, hist_range, mode, now)?;
                    output.oxr_historical.insert(base.clone(), rep);
                } else {
                    let rep = cache.update_oxr_latest(&client, base, mode, now)?;
                    output.oxr_latest.insert(base.clone(), rep);
                }
            }
        }

        JsonOutput::encode(&output, compact)
    }

    fn run_oxr_hist(
        cache: &mut SqliteCache,
        client: &OxrClient,
        base: &str,
        range: DateRange,
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<UpdateReport, CliError> {
        Ok(cache.update_oxr_historical(client, base, range, mode, now)?)
    }
}

/// CLI arguments for top-level `marketfeed validate`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidateCommand {
    /// Optional comma-separated subset of configured symbols to validate.
    #[arg(long, value_delimiter = ',')]
    symbols: Vec<String>,
    /// Optional bitemporal `as-of` UTC timestamp (RFC3339).
    #[arg(long)]
    as_of: Option<DateTime<Utc>>,
    /// Optional explicit reference UTC timestamp (defaults to current UTC time).
    #[arg(long)]
    now: Option<DateTime<Utc>>,
    /// Filter output diagnostics to at least this severity (`info`, `warning`, `error`).
    #[arg(long)]
    min_severity: Option<CliSeverity>,
    /// Exit with code `3` when diagnostics meet or exceed this threshold (`never`, `warning`, `error`).
    #[arg(long, default_value = "error")]
    fail_on: ValidateFailOn,
}

impl ValidateCommand {
    pub(crate) fn run(
        self,
        paths: &ResourcePaths,
        compact: bool,
    ) -> Result<(String, CliOutcome), CliError> {
        let config = paths.load_series_config()?;
        let cache = paths.open_cache()?;
        let engine = SeriesEngine::new(cache, config)?;
        let symbol_filter = if self.symbols.is_empty() {
            None
        } else {
            Some(self.symbols.as_slice())
        };
        let now = self.now.unwrap_or_else(Utc::now);
        let full_report = engine.validate(symbol_filter, now, self.as_of)?;

        let outcome = match self.fail_on {
            ValidateFailOn::Never => CliOutcome::Success,
            ValidateFailOn::Warning => {
                if full_report.has_at_or_above(DiagnosticSeverity::Warning) {
                    CliOutcome::ValidationFailed
                } else {
                    CliOutcome::Success
                }
            }
            ValidateFailOn::Error => {
                if full_report.has_errors() {
                    CliOutcome::ValidationFailed
                } else {
                    CliOutcome::Success
                }
            }
        };

        let displayed = match self.min_severity {
            Some(min) => full_report.filter_min_severity(DiagnosticSeverity::from(min)),
            None => full_report,
        };

        let json = JsonOutput::encode(&displayed, compact)?;
        Ok((json, outcome))
    }
}
