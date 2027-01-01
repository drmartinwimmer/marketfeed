use crate::adjustment::{AdjustmentCalculator, AdjustmentMode};
use crate::config::SeriesConfig;
use crate::error::SeriesError;
use crate::fx::{FxConverter, FxLegs, ResolvedExchangeRate};
use crate::numeric::FloatExt;
use crate::plan::CacheUpdatePlan;
use crate::projection::{project_day, project_dividend, project_split};
use crate::registry::{ConversionPath, SymbolId, SymbolRegistry, SymbolSummary};
use crate::series::{DailySeries, TimeSeries};
use crate::validation::{SeriesValidator, ValidationReport};
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed_cache::{DateRange, MarketfeedCache};
use serde::{Deserialize, Serialize};

/// Result of a single-date nearest-point price lookup.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct ResolvedPrice {
    /// Canonical symbol resolved.
    pub symbol: String,
    /// Currency in which `value` is denominated.
    pub base: String,
    /// Date originally requested by the caller.
    pub requested_date: NaiveDate,
    /// Actual observation date of the symbol price used.
    pub observed_date: NaiveDate,
    /// Actual FX observation date used when conversion occurred (`None` if no conversion needed).
    pub fx_observed_date: Option<NaiveDate>,
    /// Resolved finite price value.
    pub value: f64,
    /// Adjustment mode applied.
    pub adjustment: AdjustmentMode,
}

/// High-level, read-only facade constructing normalized multi-track time series, adjustments,
/// FX conversions, cache update plans, and validation reports over any [`MarketfeedCache`].
#[derive(Debug, Clone)]
pub struct SeriesEngine<C> {
    cache: C,
    config: SeriesConfig,
    registry: SymbolRegistry,
}

impl<C: MarketfeedCache> SeriesEngine<C> {
    /// Constructs a validated [`SeriesEngine`] backed by `cache` and declarative `config`.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError`] if `config` contains duplicate symbols/aliases, unresolved or
    /// cyclic base currencies, or invalid static source parameters.
    pub fn new(cache: C, config: SeriesConfig) -> Result<Self, SeriesError> {
        let registry = SymbolRegistry::build(&config)?;
        Ok(Self {
            cache,
            config,
            registry,
        })
    }

    /// Returns the active declarative [`SeriesConfig`].
    #[must_use]
    pub const fn config(&self) -> &SeriesConfig {
        &self.config
    }

    /// Returns a shared reference to the underlying [`MarketfeedCache`].
    #[must_use]
    pub const fn cache(&self) -> &C {
        &self.cache
    }

    /// Consumes the engine and returns the underlying cache backend.
    #[must_use]
    pub fn into_cache(self) -> C {
        self.cache
    }

    /// Lists all configured symbols in deterministic alphabetical order.
    #[must_use]
    pub fn list_symbols(&self) -> Vec<SymbolSummary> {
        self.registry.summaries()
    }

    /// Resolves a canonical symbol name or alias to its canonical name.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::UnknownSymbol`] if `symbol` is unregistered.
    pub fn canonical_symbol(&self, symbol: &str) -> Result<&str, SeriesError> {
        self.registry.canonical_name(symbol)
    }

    /// Returns the configured base currency for `symbol` (or alias).
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::UnknownSymbol`] if `symbol` is unregistered.
    pub fn symbol_base(&self, symbol: &str) -> Result<&str, SeriesError> {
        Ok(self.registry.resolve(symbol)?.base.as_str())
    }

    /// Constructs a symbol's [`DailySeries`] with the requested [`AdjustmentMode`], optional
    /// strict exact-date FX conversion (`convert`), optional `range`, and optional bitemporal
    /// `as_of` cutoff.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError`] on unknown symbol/currency, disconnected base graphs, cache read
    /// failure, or non-finite numeric values.
    pub fn day_series(
        &self,
        symbol: &str,
        range: Option<DateRange>,
        mode: AdjustmentMode,
        convert: Option<&str>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<DailySeries, SeriesError> {
        let sym_id = self.registry.resolve_id(symbol)?;
        let sym_cfg = self.registry.resolve(symbol)?;

        // Always load full split/dividend history when computing backward-propagated adjustments
        // so corporate actions occurring after `range.end` still scale earlier prices accurately.
        let splits = project_split(&self.cache, sym_cfg, None, as_of)?;

        let adjusted_day = match mode {
            AdjustmentMode::Raw => project_day(&self.cache, sym_cfg, &splits, range, as_of)?,
            AdjustmentMode::SplitAdjusted => {
                let mut raw = project_day(&self.cache, sym_cfg, &splits, range, as_of)?;
                let factors = AdjustmentCalculator::split_factors(&splits)?;
                AdjustmentCalculator::apply_backward_in_place(&mut raw, &factors)?;
                raw
            }
            AdjustmentMode::TotalReturn => {
                // Full unadjusted day series is needed to evaluate `(close - div) / close` on
                // future dividend dates after `range.end`.
                let mut full_day = project_day(&self.cache, sym_cfg, &splits, None, as_of)?;
                let dividends = project_dividend(&self.cache, sym_cfg, None, as_of)?;
                let factors =
                    AdjustmentCalculator::total_return_factors(&full_day, &dividends, &splits)?;
                AdjustmentCalculator::apply_backward_in_place(&mut full_day, &factors)?;
                match range {
                    Some(req) if !full_day.is_empty() => full_day.slice(req),
                    _ => full_day,
                }
            }
        };

        let Some(target_base) = convert else {
            return Ok(adjusted_day);
        };

        let Some(native_base_id) = self.registry.base_id(sym_id) else {
            return Err(SeriesError::UnknownBase {
                symbol: sym_cfg.symbol.clone(),
                base: sym_cfg.base.clone(),
            });
        };
        let target_base_id = self.registry.resolve_id(target_base)?;
        let path = self
            .registry
            .conversion_path(native_base_id, target_base_id)?;
        if path == ConversionPath::Identity {
            return Ok(adjusted_day);
        }

        let fx_range = adjusted_day.date_range().or(range);
        let legs = self.load_fx_legs(path, fx_range, as_of)?;
        FxConverter::convert_series(&adjusted_day, &legs)
    }

    /// Constructs a symbol's sparse [`TimeSeries`] of per-share dividend payouts.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError`] on unknown symbol, cache error, or non-finite values.
    pub fn dividend_series(
        &self,
        symbol: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<TimeSeries, SeriesError> {
        let sym_cfg = self.registry.resolve(symbol)?;
        project_dividend(&self.cache, sym_cfg, range, as_of)
    }

    /// Constructs a symbol's sparse [`TimeSeries`] of stock split ratios.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError`] on unknown symbol, cache error, or non-finite values.
    pub fn split_series(
        &self,
        symbol: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<TimeSeries, SeriesError> {
        let sym_cfg = self.registry.resolve(symbol)?;
        project_split(&self.cache, sym_cfg, range, as_of)
    }

    /// Constructs a symbol's derived [`TimeSeries`] of per-event adjustment factors for `mode`.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError`] on unknown symbol, cache error, or non-finite values.
    pub fn adjustment_series(
        &self,
        symbol: &str,
        mode: AdjustmentMode,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<TimeSeries, SeriesError> {
        let sym_cfg = self.registry.resolve(symbol)?;
        let splits = project_split(&self.cache, sym_cfg, None, as_of)?;
        let factors = match mode {
            AdjustmentMode::Raw => TimeSeries::empty(),
            AdjustmentMode::SplitAdjusted => AdjustmentCalculator::split_factors(&splits)?,
            AdjustmentMode::TotalReturn => {
                let day = project_day(&self.cache, sym_cfg, &splits, None, as_of)?;
                let dividends = project_dividend(&self.cache, sym_cfg, None, as_of)?;
                AdjustmentCalculator::total_return_factors(&day, &dividends, &splits)?
            }
        };
        Ok(match range {
            Some(r) => factors.slice(r),
            None => factors,
        })
    }

    /// Resolves a single-date nearest-point FX exchange rate (`1 unit of from` in `to`).
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError`] on unknown symbol, disconnected base graphs, cache error, or
    /// non-finite values.
    pub fn exchange_rate_near(
        &self,
        from: &str,
        to: &str,
        date: NaiveDate,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<Option<ResolvedExchangeRate>, SeriesError> {
        let from_id = self.registry.resolve_id(from)?;
        let to_id = self.registry.resolve_id(to)?;
        let from_canonical = self.registry.canonical_name(from)?;
        let to_canonical = self.registry.canonical_name(to)?;
        let path = self.registry.conversion_path(from_id, to_id)?;
        let legs = self.load_fx_legs(path, None, as_of)?;
        FxConverter::rate_near(from_canonical, to_canonical, date, &legs)
    }

    /// Resolves a single-date nearest-point price for `symbol`, optionally adjusted and converted
    /// into `convert` currency.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError`] on unknown symbol/currency, disconnected bases, cache error, or
    /// non-finite values.
    pub fn price_near(
        &self,
        symbol: &str,
        date: NaiveDate,
        mode: AdjustmentMode,
        convert: Option<&str>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<Option<ResolvedPrice>, SeriesError> {
        let sym_cfg = self.registry.resolve(symbol)?;
        let splits = project_split(&self.cache, sym_cfg, None, as_of)?;
        let raw_day = project_day(&self.cache, sym_cfg, &splits, None, as_of)?;
        let Some(point) = raw_day.point_near(date) else {
            return Ok(None);
        };

        let factors = match mode {
            AdjustmentMode::Raw => TimeSeries::empty(),
            AdjustmentMode::SplitAdjusted => AdjustmentCalculator::split_factors(&splits)?,
            AdjustmentMode::TotalReturn => {
                let dividends = project_dividend(&self.cache, sym_cfg, None, as_of)?;
                AdjustmentCalculator::total_return_factors(&raw_day, &dividends, &splits)?
            }
        };
        let adj_factor = AdjustmentCalculator::factor_on_date(&factors, point.date)?;
        let adjusted_price = (point.value * adj_factor)
            .require_finite(|| SeriesError::AdjustmentOverflow { date: point.date })?;

        let target_base = match convert {
            Some(target) => self.registry.canonical_name(target)?,
            None => self.registry.canonical_name(&sym_cfg.base)?,
        };
        let native_base = self.registry.canonical_name(&sym_cfg.base)?;

        if target_base == native_base {
            return Ok(Some(ResolvedPrice {
                symbol: sym_cfg.symbol.clone(),
                base: target_base.to_string(),
                requested_date: date,
                observed_date: point.date,
                fx_observed_date: None,
                value: adjusted_price,
                adjustment: mode,
            }));
        }

        let Some(fx) = self.exchange_rate_near(native_base, target_base, point.date, as_of)? else {
            return Ok(None);
        };
        let converted = (adjusted_price * fx.rate)
            .require_finite(|| SeriesError::FxConversionOverflow { date: point.date })?;

        Ok(Some(ResolvedPrice {
            symbol: sym_cfg.symbol.clone(),
            base: target_base.to_string(),
            requested_date: date,
            observed_date: point.date,
            fx_observed_date: Some(fx.observed_date),
            value: converted,
            adjustment: mode,
        }))
    }

    /// Derives a pure, deduplicated [`CacheUpdatePlan`] listing the upstream provider targets
    /// required by `symbols` (or all configured symbols when `None`).
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::UnknownSymbol`] if any requested symbol is unregistered.
    pub fn plan_cache_updates(
        &self,
        symbols: Option<&[String]>,
    ) -> Result<CacheUpdatePlan, SeriesError> {
        CacheUpdatePlan::derive(&self.registry, symbols)
    }

    /// Runs the pure, offline validation pass over `symbols` (or all configured symbols when
    /// `None`) evaluated at `now` and optional bitemporal cutoff `as_of`.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError`] on unknown symbol, cache read failure, or arithmetic overflow.
    pub fn validate(
        &self,
        symbols: Option<&[String]>,
        now: DateTime<Utc>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<ValidationReport, SeriesError> {
        SeriesValidator::validate(&self.cache, &self.registry, symbols, now, as_of)
    }

    fn load_fx_legs(
        &self,
        path: ConversionPath,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<FxLegs, SeriesError> {
        match path {
            ConversionPath::Identity => Ok(FxLegs::Identity),
            ConversionPath::Multiply(id) => {
                Ok(FxLegs::Multiply(self.load_fx_leg(id, range, as_of)?))
            }
            ConversionPath::Divide(id) => Ok(FxLegs::Divide(self.load_fx_leg(id, range, as_of)?)),
            ConversionPath::Cross { multiply, divide } => Ok(FxLegs::Cross {
                multiply: self.load_fx_leg(multiply, range, as_of)?,
                divide: self.load_fx_leg(divide, range, as_of)?,
            }),
        }
    }

    fn load_fx_leg(
        &self,
        id: SymbolId,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<DailySeries, SeriesError> {
        let Some(leg_cfg) = self.registry.get(id) else {
            return Ok(DailySeries::empty());
        };
        let splits = project_split(&self.cache, leg_cfg, None, as_of)?;
        project_day(&self.cache, leg_cfg, &splits, range, as_of)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        DaySourceInputConfig, DaySourceKind, DayTrackConfig, DayValidatorConfig,
        EventFrequencyRule, EventSourceInputConfig, EventSourceKind, EventTrackConfig,
        EventValidatorConfig, ManualPointConfig, SymbolConfig, TimeWindow,
    };
    use crate::series::{DaySlot, SeriesPoint, SeriesTrack};
    use crate::validation::{DiagnosticCode, DiagnosticSeverity, ValidationDiagnostic};
    use chrono::TimeZone;
    use googletest::prelude::*;
    use marketfeed::investing::InvestingEntry;
    use marketfeed::marketstack::MarketstackEodEntry;
    use marketfeed::oxr::OxrRates;
    use marketfeed_cache::{CacheConfig, ImportMetadata, OxrEndpointKind, SqliteCache};
    use rust_decimal::Decimal;
    use std::collections::BTreeMap;

    fn d(year: i32, month: u32, day: u32) -> Result<NaiveDate, Box<dyn std::error::Error>> {
        NaiveDate::from_ymd_opt(year, month, day).ok_or_else(|| "invalid date".into())
    }

    fn utc(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
    ) -> Result<DateTime<Utc>, Box<dyn std::error::Error>> {
        Utc.with_ymd_and_hms(year, month, day, hour, 0, 0)
            .single()
            .ok_or_else(|| "invalid timestamp".into())
    }

    fn ms_entry(
        symbol: &str,
        date: NaiveDate,
        close: i64,
        dividend: Option<Decimal>,
        split_factor: Option<Decimal>,
        currency: &str,
    ) -> Result<MarketstackEodEntry, Box<dyn std::error::Error>> {
        let dt = date
            .and_hms_opt(0, 0, 0)
            .map(|n| Utc.from_utc_datetime(&n))
            .ok_or("dt")?;
        Ok(MarketstackEodEntry {
            date: dt,
            open: Some(Decimal::from(close)),
            adj_open: None,
            close: Some(Decimal::from(close)),
            adj_close: None,
            high: Some(Decimal::from(close)),
            adj_high: None,
            low: Some(Decimal::from(close)),
            adj_low: None,
            volume: Some(Decimal::from(1_000)),
            adj_volume: None,
            split_factor,
            dividend,
            name: Some(symbol.to_string()),
            symbol: symbol.to_string(),
            exchange: "XNAS".to_string(),
            exchange_code: Some("NASDAQ".to_string()),
            asset_type: Some("Stock".to_string()),
            price_currency: Some(currency.to_string()),
        })
    }

    fn oxr_snapshot(
        date: NaiveDate,
        eur_per_usd: Decimal,
    ) -> Result<OxrRates, Box<dyn std::error::Error>> {
        let ts = date
            .and_hms_opt(23, 59, 59)
            .map(|n| Utc.from_utc_datetime(&n).timestamp())
            .ok_or("ts")?;
        Ok(OxrRates {
            timestamp: ts,
            base: "USD".to_string(),
            rates: BTreeMap::from([("EUR".to_string(), eur_per_usd)]),
            disclaimer: "d".to_string(),
            license: "l".to_string(),
        })
    }

    #[googletest::test]
    fn compose_multi_source_adjust_convert_fx_and_reconstruct_as_of()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut cache = SqliteCache::open_in_memory(CacheConfig::default())?;
        let t1 = utc(2025, 1, 10, 12)?;
        let t2 = utc(2025, 1, 12, 12)?;

        // Import split-adjusted Investing.com CSV for Jan 1..Jan 2 (pre-split price 50 = 100 unadj).
        cache.import_investing(
            "aapl_hist",
            &[
                InvestingEntry {
                    date: d(2025, 1, 1)?,
                    price: Some(Decimal::from(50)),
                    open: None,
                    high: None,
                    low: None,
                    volume: None,
                    change_percent: None,
                },
                InvestingEntry {
                    date: d(2025, 1, 2)?,
                    price: Some(Decimal::from(50)),
                    open: None,
                    high: None,
                    low: None,
                    volume: None,
                    change_percent: None,
                },
            ],
            &ImportMetadata::new(t1),
        )?;

        // Marketstack EOD for Jan 2..Jan 4 with 2-for-1 split on Jan 3 & dividend 2.5 on Jan 4.
        cache.import_marketstack_eod(
            &[
                ms_entry("AAPL", d(2025, 1, 2)?, 100, None, None, "USD")?,
                ms_entry(
                    "AAPL",
                    d(2025, 1, 3)?,
                    50,
                    None,
                    Some(Decimal::from(2)),
                    "USD",
                )?,
                ms_entry(
                    "AAPL",
                    d(2025, 1, 4)?,
                    50,
                    Some(Decimal::new(25, 1)),
                    None,
                    "USD",
                )?,
            ],
            &ImportMetadata::new(t1),
        )?;

        // Later revision on Jan 4 at t2 (bitemporal test: price revised from 50 -> 55).
        cache.import_marketstack_eod(
            &[ms_entry(
                "AAPL",
                d(2025, 1, 4)?,
                55,
                Some(Decimal::new(25, 1)),
                None,
                "USD",
            )?],
            &ImportMetadata::new(t2),
        )?;

        // OXR EUR rates on Jan 1, Jan 2, Jan 4 (deliberately missing Jan 3 to test strict FX!).
        cache.import_oxr_rates(
            OxrEndpointKind::Historical,
            &[
                oxr_snapshot(d(2025, 1, 1)?, Decimal::new(8, 1))?, // 0.8 EUR/USD -> 1 EUR = 1.25 USD
                oxr_snapshot(d(2025, 1, 2)?, Decimal::new(8, 1))?,
                oxr_snapshot(d(2025, 1, 4)?, Decimal::new(8, 1))?,
            ],
            &ImportMetadata::new(t1),
        )?;

        let config = SeriesConfig {
            symbols: vec![
                SymbolConfig {
                    symbol: "USD".to_string(),
                    base: "USD".to_string(),
                    display: None,
                    aliases: Vec::new(),
                    day: None,
                    dividend: None,
                    split: None,
                    note: None,
                },
                SymbolConfig {
                    symbol: "EUR".to_string(),
                    base: "USD".to_string(),
                    display: None,
                    aliases: Vec::new(),
                    day: Some(DayTrackConfig {
                        sources: vec![DaySourceInputConfig {
                            source: DaySourceKind::Oxr {
                                currency: "EUR".to_string(),
                                oxr_base: "USD".to_string(),
                            },
                            earliest: None,
                            latest: None,
                            scale: None,
                            exclude_dates: Vec::new(),
                            exclude_ranges: Vec::new(),
                            split_adjusted: false,
                            reason: None,
                            note: None,
                        }],
                        validator: DayValidatorConfig::default(),
                    }),
                    dividend: None,
                    split: None,
                    note: None,
                },
                SymbolConfig {
                    symbol: "AAPL".to_string(),
                    base: "USD".to_string(),
                    display: Some("Apple".to_string()),
                    aliases: vec!["APPLE".to_string()],
                    day: Some(DayTrackConfig {
                        sources: vec![
                            DaySourceInputConfig {
                                source: DaySourceKind::MarketstackEod {
                                    symbol: "AAPL".to_string(),
                                    exchange: None,
                                },
                                earliest: None,
                                latest: None,
                                scale: None,
                                exclude_dates: Vec::new(),
                                exclude_ranges: Vec::new(),
                                split_adjusted: false,
                                reason: None,
                                note: None,
                            },
                            DaySourceInputConfig {
                                source: DaySourceKind::Investing {
                                    source_key: "aapl_hist".to_string(),
                                },
                                earliest: None,
                                latest: None,
                                scale: None,
                                exclude_dates: Vec::new(),
                                exclude_ranges: Vec::new(),
                                split_adjusted: true,
                                reason: Some("historical backfill".to_string()),
                                note: None,
                            },
                        ],
                        validator: DayValidatorConfig::default(),
                    }),
                    dividend: Some(EventTrackConfig {
                        sources: vec![EventSourceInputConfig {
                            source: EventSourceKind::MarketstackEod {
                                symbol: "AAPL".to_string(),
                                exchange: None,
                            },
                            earliest: None,
                            latest: None,
                            scale: None,
                            exclude_dates: Vec::new(),
                            exclude_ranges: Vec::new(),
                            reason: None,
                            note: None,
                        }],
                        validator: EventValidatorConfig::default(),
                    }),
                    split: Some(EventTrackConfig {
                        sources: vec![EventSourceInputConfig {
                            source: EventSourceKind::MarketstackEod {
                                symbol: "AAPL".to_string(),
                                exchange: None,
                            },
                            earliest: None,
                            latest: None,
                            scale: None,
                            exclude_dates: Vec::new(),
                            exclude_ranges: Vec::new(),
                            reason: None,
                            note: None,
                        }],
                        validator: EventValidatorConfig::default(),
                    }),
                    note: None,
                },
            ],
        };

        let engine = SeriesEngine::new(cache, config)?;

        // Latest Raw view (via alias): Jan 1 un-adjusted to 100.0, Jan 4 revised to 55.0.
        let raw_latest = engine.day_series("APPLE", None, AdjustmentMode::Raw, None, None)?;
        assert_that!(raw_latest.value_at(d(2025, 1, 1)?), some(eq(100.0)));
        assert_that!(raw_latest.value_at(d(2025, 1, 3)?), some(eq(50.0)));
        assert_that!(raw_latest.value_at(d(2025, 1, 4)?), some(eq(55.0)));

        // Bitemporal as_of t1: Jan 4 returns original 50.0.
        let raw_as_of = engine.day_series("AAPL", None, AdjustmentMode::Raw, None, Some(t1))?;
        assert_that!(raw_as_of.value_at(d(2025, 1, 4)?), some(eq(50.0)));

        // SplitAdjusted view: Jan 1 and Jan 2 scaled by 0.5 back to 50.0!
        let split_adj =
            engine.day_series("AAPL", None, AdjustmentMode::SplitAdjusted, None, Some(t1))?;
        assert_that!(split_adj.value_at(d(2025, 1, 1)?), some(eq(50.0)));
        assert_that!(split_adj.value_at(d(2025, 1, 3)?), some(eq(50.0)));

        // TotalReturn view as_of t1: Jan 4 dividend 2.5 on close 50 -> factor 0.95 applied before Jan 4.
        let tr = engine.day_series("AAPL", None, AdjustmentMode::TotalReturn, None, Some(t1))?;
        assert_that!(tr.value_at(d(2025, 1, 1)?), some(near(47.5, 1e-12)));
        assert_that!(tr.value_at(d(2025, 1, 3)?), some(near(47.5, 1e-12)));
        assert_that!(tr.value_at(d(2025, 1, 4)?), some(near(50.0, 1e-12)));

        // Strict exact-date FX conversion to EUR: USD * (1 / 1.25) = USD * 0.8; Jan 3 missing FX -> Gap!
        let in_eur = engine.day_series(
            "AAPL",
            None,
            AdjustmentMode::SplitAdjusted,
            Some("EUR"),
            Some(t1),
        )?;
        assert_that!(in_eur.value_at(d(2025, 1, 1)?), some(near(40.0, 1e-12)));
        assert_that!(in_eur.slot_at(d(2025, 1, 3)?), eq(DaySlot::Gap));
        assert_that!(in_eur.value_at(d(2025, 1, 4)?), some(near(40.0, 1e-12)));

        // Explicit nearest-date point lookup resolves Jan 3 using Jan 2 EUR FX rate!
        let near_price = engine
            .price_near(
                "AAPL",
                d(2025, 1, 3)?,
                AdjustmentMode::SplitAdjusted,
                Some("EUR"),
                Some(t1),
            )?
            .ok_or("missing price_near")?;
        assert_that!(near_price.observed_date, eq(d(2025, 1, 3)?));
        assert_that!(near_price.fx_observed_date, some(eq(d(2025, 1, 2)?)));
        assert_that!(near_price.value, near(40.0, 1e-12));

        // Update plan deduplicates upstream targets.
        let plan = engine.plan_cache_updates(None)?;
        assert_that!(plan.marketstack_symbols.contains("AAPL"), eq(true));
        assert_that!(plan.oxr_bases.contains("USD"), eq(true));
        Ok(())
    }

    #[googletest::test]
    fn validate_surfaces_cliffs_gaps_discrepancies_currency_and_frequency()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut cache = SqliteCache::open_in_memory(CacheConfig::default())?;
        let t1 = utc(2025, 1, 20, 12)?;

        // Primary Marketstack entries imported as two separate batches so Jan 3..=Jan 8 is an
        // uncovered cache gap (6 days > max_gap_days 4), plus wrong currency ("GBP") and a cliff.
        cache.import_marketstack_eod(
            &[
                ms_entry("BAD", d(2025, 1, 1)?, 100, None, None, "GBP")?,
                ms_entry("BAD", d(2025, 1, 2)?, 20, None, None, "USD")?,
            ],
            &ImportMetadata::new(t1),
        )?;
        cache.import_marketstack_eod(
            &[ms_entry("BAD", d(2025, 1, 9)?, 21, None, None, "USD")?],
            &ImportMetadata::new(t1),
        )?;

        let config = SeriesConfig {
            symbols: vec![
                SymbolConfig {
                    symbol: "USD".to_string(),
                    base: "USD".to_string(),
                    display: None,
                    aliases: Vec::new(),
                    day: None,
                    dividend: None,
                    split: None,
                    note: None,
                },
                SymbolConfig {
                    symbol: "BAD".to_string(),
                    base: "USD".to_string(),
                    display: None,
                    aliases: Vec::new(),
                    day: Some(DayTrackConfig {
                        sources: vec![DaySourceInputConfig {
                            source: DaySourceKind::MarketstackEod {
                                symbol: "BAD".to_string(),
                                exchange: None,
                            },
                            earliest: None,
                            latest: None,
                            scale: None,
                            exclude_dates: Vec::new(),
                            exclude_ranges: Vec::new(),
                            split_adjusted: false,
                            reason: None,
                            note: None,
                        }],
                        validator: DayValidatorConfig {
                            max_age: Some(TimeWindow::Days(5)),
                            max_gap_days: Some(4),
                            max_daily_change_ratio: Some(0.5),
                            discrepancy_tolerance: Some(0.01),
                            check_currency: true,
                            validate_sources: vec![DaySourceInputConfig {
                                source: DaySourceKind::Manual {
                                    points: vec![
                                        ManualPointConfig {
                                            date: d(2025, 1, 1)?,
                                            value: 125.0,
                                            reason: Some("cross-check".to_string()),
                                            note: None,
                                        },
                                        ManualPointConfig {
                                            date: d(2025, 1, 5)?,
                                            value: 20.0,
                                            reason: None,
                                            note: None,
                                        },
                                    ],
                                },
                                earliest: None,
                                latest: None,
                                scale: None,
                                exclude_dates: Vec::new(),
                                exclude_ranges: Vec::new(),
                                split_adjusted: false,
                                reason: None,
                                note: None,
                            }],
                        },
                    }),
                    dividend: Some(EventTrackConfig {
                        sources: vec![EventSourceInputConfig {
                            source: EventSourceKind::Manual {
                                points: vec![ManualPointConfig {
                                    date: d(2025, 1, 2)?,
                                    value: 25.0,
                                    reason: None,
                                    note: None,
                                }],
                            },
                            earliest: None,
                            latest: None,
                            scale: None,
                            exclude_dates: Vec::new(),
                            exclude_ranges: Vec::new(),
                            reason: None,
                            note: None,
                        }],
                        validator: EventValidatorConfig {
                            max_age: None,
                            discrepancy_tolerance: None,
                            frequency: Some(EventFrequencyRule {
                                window: TimeWindow::Days(30),
                                min_events: Some(2),
                                max_events: Some(4),
                            }),
                            validate_sources: Vec::new(),
                        },
                    }),
                    split: None,
                    note: None,
                },
            ],
        };

        let engine = SeriesEngine::new(cache, config)?;
        let report = engine.validate(None, utc(2025, 1, 20, 12)?, None)?;
        let codes: Vec<DiagnosticCode> = report
            .diagnostics
            .iter()
            .map(ValidationDiagnostic::code)
            .collect();

        assert_that!(report.has_errors(), eq(true));
        assert_that!(codes.contains(&DiagnosticCode::CurrencyMismatch), eq(true));
        assert_that!(codes.contains(&DiagnosticCode::PriceCliff), eq(true));
        assert_that!(
            codes.contains(&DiagnosticCode::CoverageGapExceeded),
            eq(true)
        );
        assert_that!(codes.contains(&DiagnosticCode::MaxAgeExceeded), eq(true));
        assert_that!(
            codes.contains(&DiagnosticCode::CrossSourceDiscrepancy),
            eq(true)
        );
        assert_that!(
            codes.contains(&DiagnosticCode::CrossSourceMissingPoint),
            eq(true)
        );
        assert_that!(
            codes.contains(&DiagnosticCode::DividendExceedsClose),
            eq(true)
        );
        assert_that!(
            codes.contains(&DiagnosticCode::EventFrequencyOutOfBounds),
            eq(true)
        );

        let errors_only = report.filter_min_severity(DiagnosticSeverity::Error);
        assert_that!(
            errors_only
                .diagnostics
                .iter()
                .all(|d| d.severity() == DiagnosticSeverity::Error),
            eq(true)
        );

        let encoded = serde_json::to_string(&report)?;
        let decoded: ValidationReport = serde_json::from_str(&encoded)?;
        assert_that!(&decoded, eq(&report));

        // Verify track summaries include expected tracks.
        let bad_summary = engine
            .list_symbols()
            .into_iter()
            .find(|s| s.symbol == "BAD")
            .ok_or("missing BAD")?;
        assert_that!(bad_summary.tracks.contains(&SeriesTrack::Day), eq(true));
        assert_that!(
            bad_summary.tracks.contains(&SeriesTrack::Dividend),
            eq(true)
        );
        assert_that!(
            bad_summary.tracks.contains(&SeriesTrack::Adjustment),
            eq(true)
        );
        assert_that!(
            engine.dividend_series("BAD", None, None)?.points(),
            eq(&[SeriesPoint::new(d(2025, 1, 2)?, 25.0)])
        );
        Ok(())
    }

    #[googletest::test]
    fn excluded_date_becomes_gap_rather_than_no_trading() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut cache = SqliteCache::open_in_memory(CacheConfig::default())?;
        let t1 = utc(2025, 1, 10, 12)?;

        cache.import_marketstack_eod(
            &[
                ms_entry("EXCL", d(2025, 1, 1)?, 100, None, None, "USD")?,
                ms_entry("EXCL", d(2025, 1, 2)?, 9999, None, None, "USD")?,
                ms_entry("EXCL", d(2025, 1, 3)?, 101, None, None, "USD")?,
            ],
            &ImportMetadata::new(t1),
        )?;

        let config = SeriesConfig {
            symbols: vec![
                SymbolConfig {
                    symbol: "USD".to_string(),
                    base: "USD".to_string(),
                    display: None,
                    aliases: Vec::new(),
                    day: None,
                    dividend: None,
                    split: None,
                    note: None,
                },
                SymbolConfig {
                    symbol: "EXCL".to_string(),
                    base: "USD".to_string(),
                    display: None,
                    aliases: Vec::new(),
                    day: Some(DayTrackConfig {
                        sources: vec![DaySourceInputConfig {
                            source: DaySourceKind::MarketstackEod {
                                symbol: "EXCL".to_string(),
                                exchange: None,
                            },
                            earliest: None,
                            latest: None,
                            scale: None,
                            exclude_dates: vec![d(2025, 1, 2)?],
                            exclude_ranges: Vec::new(),
                            split_adjusted: false,
                            reason: Some("exclude corrupt spike".to_string()),
                            note: None,
                        }],
                        validator: DayValidatorConfig::default(),
                    }),
                    dividend: None,
                    split: None,
                    note: None,
                },
            ],
        };

        let engine = SeriesEngine::new(cache, config)?;
        let series = engine.day_series("EXCL", None, AdjustmentMode::Raw, None, None)?;
        assert_that!(series.slot_at(d(2025, 1, 1)?), eq(DaySlot::Present(100.0)));
        assert_that!(series.slot_at(d(2025, 1, 2)?), eq(DaySlot::Gap));
        assert_that!(series.slot_at(d(2025, 1, 3)?), eq(DaySlot::Present(101.0)));
        assert_that!(
            &series.gaps(),
            eq(&vec![DateRange {
                start: d(2025, 1, 2)?,
                end: d(2025, 1, 2)?,
            }])
        );
        Ok(())
    }

    #[googletest::test]
    fn validate_uses_single_batch_query_without_single_key_fallbacks()
    -> Result<(), Box<dyn std::error::Error>> {
        use marketfeed::coinmarketcap::CoinmarketcapAssetQuote;
        use marketfeed::investing::InvestingEntry;
        use marketfeed::marketstack::MarketstackEodEntry;
        use marketfeed::oxr::OxrRates;
        use marketfeed::xetra::XetraEntry;
        use marketfeed_cache::{
            BatchCacheRequest, BatchCacheResponse, CacheError, CacheResult, TimestampRange,
        };
        use std::cell::Cell;

        struct CountingCache {
            inner: SqliteCache,
            single_calls: Cell<usize>,
            batch_calls: Cell<usize>,
        }

        impl MarketfeedCache for CountingCache {
            fn marketstack_eod(
                &self,
                symbol: &str,
                range: Option<DateRange>,
                as_of: Option<DateTime<Utc>>,
            ) -> Result<CacheResult<MarketstackEodEntry>, CacheError> {
                self.single_calls.set(self.single_calls.get() + 1);
                self.inner.marketstack_eod(symbol, range, as_of)
            }

            fn coinmarketcap_quotes(
                &self,
                symbol: &str,
                range: Option<TimestampRange>,
                as_of: Option<DateTime<Utc>>,
            ) -> Result<CacheResult<CoinmarketcapAssetQuote>, CacheError> {
                self.single_calls.set(self.single_calls.get() + 1);
                self.inner.coinmarketcap_quotes(symbol, range, as_of)
            }

            fn oxr_rates(
                &self,
                base: &str,
                range: Option<DateRange>,
                as_of: Option<DateTime<Utc>>,
            ) -> Result<CacheResult<OxrRates>, CacheError> {
                self.single_calls.set(self.single_calls.get() + 1);
                self.inner.oxr_rates(base, range, as_of)
            }

            fn xetra_entries(
                &self,
                source_key: &str,
                range: Option<DateRange>,
                as_of: Option<DateTime<Utc>>,
            ) -> Result<CacheResult<XetraEntry>, CacheError> {
                self.single_calls.set(self.single_calls.get() + 1);
                self.inner.xetra_entries(source_key, range, as_of)
            }

            fn investing_entries(
                &self,
                source_key: &str,
                range: Option<DateRange>,
                as_of: Option<DateTime<Utc>>,
            ) -> Result<CacheResult<InvestingEntry>, CacheError> {
                self.single_calls.set(self.single_calls.get() + 1);
                self.inner.investing_entries(source_key, range, as_of)
            }

            fn batch_query(
                &self,
                request: &BatchCacheRequest,
            ) -> Result<BatchCacheResponse, CacheError> {
                self.batch_calls.set(self.batch_calls.get() + 1);
                self.inner.batch_query(request)
            }
        }

        let mut sqlite = SqliteCache::open_in_memory(CacheConfig::default())?;
        let entries = vec![
            ms_entry("AAPL", d(2025, 1, 2)?, 100, None, None, "USD")?,
            ms_entry("AAPL", d(2025, 1, 3)?, 101, None, None, "USD")?,
        ];
        let _ =
            sqlite.import_marketstack_eod(&entries, &ImportMetadata::new(utc(2025, 1, 4, 0)?))?;

        let config = SeriesConfig {
            symbols: vec![
                SymbolConfig {
                    symbol: "USD".to_string(),
                    base: "USD".to_string(),
                    display: None,
                    aliases: Vec::new(),
                    day: None,
                    dividend: None,
                    split: None,
                    note: None,
                },
                SymbolConfig {
                    symbol: "AAPL".to_string(),
                    base: "USD".to_string(),
                    display: None,
                    aliases: Vec::new(),
                    day: Some(DayTrackConfig {
                        sources: vec![DaySourceInputConfig {
                            source: DaySourceKind::MarketstackEod {
                                symbol: "AAPL".to_string(),
                                exchange: None,
                            },
                            earliest: None,
                            latest: None,
                            scale: None,
                            exclude_dates: Vec::new(),
                            exclude_ranges: Vec::new(),
                            split_adjusted: false,
                            reason: None,
                            note: None,
                        }],
                        validator: DayValidatorConfig::default(),
                    }),
                    dividend: None,
                    split: None,
                    note: None,
                },
            ],
        };

        let counting = CountingCache {
            inner: sqlite,
            single_calls: Cell::new(0),
            batch_calls: Cell::new(0),
        };
        let engine = SeriesEngine::new(counting, config)?;
        let report = engine.validate(None, utc(2025, 1, 4, 0)?, None)?;
        assert_that!(report.has_errors(), is_false());
        assert_that!(engine.cache().batch_calls.get(), eq(1));
        assert_that!(engine.cache().single_calls.get(), eq(0));
        Ok(())
    }
}
