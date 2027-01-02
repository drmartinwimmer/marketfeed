use crate::command::ResourceOverrides;
use crate::command::series::{
    OnlineProvider, SeriesCommand, SeriesPriceArgs, SeriesQueryArgs, SeriesUpdateArgs,
};
use crate::error::CliError;
use crate::handlers::backend::{BackendAccess, CacheBackend};
use crate::handlers::{load_series_config, optional_date_range};
use crate::output::encode_json;
use marketfeed_cache::{CacheConfig, RefreshMode, SqliteCache, UpdateReport};
use marketfeed_series::{
    AdjustmentMode, CacheUpdatePlan, DailySeries, Granularity, ResampleAnchor, SeriesEngine,
    SeriesPoint, SeriesTrack, TimeSeries,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// Output envelope for `marketfeed series query`.
#[derive(Debug, Serialize)]
#[serde(tag = "representation", rename_all = "snake_case")]
enum SeriesQueryPayload {
    Daily {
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
        series: TimeSeries,
    },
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

pub(crate) fn run(
    action: SeriesCommand,
    overrides: &ResourceOverrides,
    compact: bool,
) -> Result<String, CliError> {
    match action {
        SeriesCommand::List => run_list(overrides, compact),
        SeriesCommand::Query(args) => args.run(overrides, compact),
        SeriesCommand::Price(args) => args.run(overrides, compact),
        SeriesCommand::Update(args) => args.run(overrides, compact),
    }
}

fn run_list(overrides: &ResourceOverrides, compact: bool) -> Result<String, CliError> {
    let config = load_series_config(overrides)?;
    let dummy_cache = SqliteCache::open_in_memory(CacheConfig::default())?;
    let engine = SeriesEngine::new(dummy_cache, config)?;
    encode_json(&engine.list_symbols(), compact)
}

pub(crate) fn run_query(
    args: SeriesQueryArgs,
    overrides: &ResourceOverrides,
    compact: bool,
) -> Result<String, CliError> {
    let range = optional_date_range(args.from, args.to)?;
    let config = load_series_config(overrides)?;
    let cache = CacheBackend::open(overrides, BackendAccess::ReadOnly)?;
    let engine = SeriesEngine::new(cache, config)?;
    let canonical = engine.canonical_symbol(&args.symbol)?.to_string();
    let track = SeriesTrack::from(args.track);
    let mode = AdjustmentMode::from(args.adjustment);

    let payload = match track {
        SeriesTrack::Day => {
            let series =
                engine.day_series(&canonical, range, mode, args.convert.as_deref(), args.as_of)?;
            let base = match &args.convert {
                Some(target) => engine.canonical_symbol(target)?.to_string(),
                None => engine.symbol_base(&canonical)?.to_string(),
            };
            let granularity = Granularity::from(args.granularity);
            let anchor = ResampleAnchor::from(args.anchor);
            if granularity == Granularity::Day {
                SeriesQueryPayload::Daily {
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
            series: engine.dividend_series(&canonical, range, args.as_of)?,
        },
        SeriesTrack::Split => SeriesQueryPayload::Events {
            symbol: canonical.clone(),
            track,
            series: engine.split_series(&canonical, range, args.as_of)?,
        },
        SeriesTrack::Adjustment => SeriesQueryPayload::Events {
            symbol: canonical.clone(),
            track,
            series: engine.adjustment_series(&canonical, mode, range, args.as_of)?,
        },
    };

    encode_json(&payload, compact)
}

pub(crate) fn run_price(
    args: SeriesPriceArgs,
    overrides: &ResourceOverrides,
    compact: bool,
) -> Result<String, CliError> {
    let config = load_series_config(overrides)?;
    let cache = CacheBackend::open(overrides, BackendAccess::ReadOnly)?;
    let engine = SeriesEngine::new(cache, config)?;
    let resolved = engine.price_near(
        &args.symbol,
        args.date,
        AdjustmentMode::from(args.adjustment),
        args.convert.as_deref(),
        args.as_of,
    )?;
    encode_json(&resolved, compact)
}

pub(crate) fn run_update(
    args: SeriesUpdateArgs,
    overrides: &ResourceOverrides,
    compact: bool,
) -> Result<String, CliError> {
    let range = optional_date_range(args.from, args.to)?;
    let config = load_series_config(overrides)?;
    let backend = CacheBackend::open(overrides, BackendAccess::ReadWrite)?;
    let engine = SeriesEngine::new(backend, config)?;
    let symbol_filter = if args.symbols.is_empty() {
        None
    } else {
        Some(args.symbols.as_slice())
    };
    let plan = engine.plan_cache_updates(symbol_filter)?;
    let mut backend = engine.into_cache();

    let allow_all = args.providers.is_empty();
    let allowed: BTreeSet<OnlineProvider> = args.providers.into_iter().collect();
    let run_ms = (allow_all || allowed.contains(&OnlineProvider::Marketstack))
        && !plan.marketstack_symbols.is_empty();
    let run_cmc = (allow_all || allowed.contains(&OnlineProvider::Coinmarketcap))
        && !plan.coinmarketcap_targets.is_empty();
    let run_oxr =
        (allow_all || allowed.contains(&OnlineProvider::Oxr)) && !plan.oxr_bases.is_empty();

    let mode = if args.force {
        RefreshMode::Force
    } else {
        RefreshMode::IfStale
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
        let symbols: Vec<String> = plan.marketstack_symbols.iter().cloned().collect();
        if args.history {
            for sym in &symbols {
                let rep = backend.update_marketstack_history(sym, range, mode)?;
                output.marketstack_history.insert(sym.clone(), rep);
            }
        } else {
            output.marketstack_recent = Some(backend.update_marketstack_recent(&symbols, mode)?);
        }
    }

    if run_cmc {
        let symbols: Vec<String> = plan.coinmarketcap_targets.keys().cloned().collect();
        let converts: BTreeSet<String> = plan
            .coinmarketcap_targets
            .values()
            .flatten()
            .cloned()
            .collect();
        let convert_vec: Vec<String> = converts.into_iter().collect();
        let rep = backend.update_coinmarketcap(&symbols, &convert_vec, mode)?;
        output.coinmarketcap.push(rep);
    }

    if run_oxr {
        for base in &plan.oxr_bases {
            if args.history {
                let hist_range = range.ok_or(CliError::OxrHistoryRequiresDateRange)?;
                let rep = backend.update_oxr_historical(base, hist_range, mode)?;
                output.oxr_historical.insert(base.clone(), rep);
            } else {
                let rep = backend.update_oxr_latest(base, mode)?;
                output.oxr_latest.insert(base.clone(), rep);
            }
        }
    }

    encode_json(&output, compact)
}
