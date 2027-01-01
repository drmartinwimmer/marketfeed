mod diagnostic;
pub(crate) mod rules;

pub use diagnostic::{DiagnosticCode, DiagnosticSeverity, RuleDiagnostic, ValidationDiagnostic};
pub use rules::{
    CoverageGapExceededDiagnostic, CrossSourceDiscrepancyDiagnostic,
    CrossSourceMissingPointDiagnostic, CurrencyMismatchDiagnostic, DividendExceedsCloseDiagnostic,
    EmptySourcesDiagnostic, EventFrequencyOutOfBoundsDiagnostic, MaxAgeExceededDiagnostic,
    NegativeDividendDiagnostic, NonPositivePriceDiagnostic, NonPositiveSplitDiagnostic,
    PriceCliffDiagnostic,
};

use crate::adjustment::{AdjustmentCalculator, CumulativeFactorSchedule};
use crate::config::{DaySourceKind, EventSourceKind, EventTrackConfig, SymbolConfig};
use crate::error::SeriesError;
use crate::projection::{project_day, project_dividend, project_split};
use crate::registry::SymbolRegistry;
use crate::series::{SeriesTrack, TimeSeries};
use crate::validation::rules::{
    config_hygiene, coverage_gap, cross_source, currency, dividend_vs_close, event_frequency,
    max_age, price_cliff, value_sanity,
};
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed_cache::{BatchCacheRequest, MarketfeedCache, PrefetchedCache};
use serde::{Deserialize, Serialize};

/// Structured, wire-serializable report returned by pure series validation.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct ValidationReport {
    /// Reference UTC timestamp used for freshness and frequency checks.
    pub evaluated_at: DateTime<Utc>,
    /// Optional bitemporal `as_of` cutoff applied to cache queries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<DateTime<Utc>>,
    /// Canonical symbols evaluated in deterministic order.
    pub checked_symbols: Vec<String>,
    /// Ordered list of structured diagnostics.
    pub diagnostics: Vec<ValidationDiagnostic>,
}

impl ValidationReport {
    /// Returns `true` if any diagnostic has severity `>= min_severity`.
    #[must_use]
    pub fn has_at_or_above(&self, min_severity: DiagnosticSeverity) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity() >= min_severity)
    }

    /// Returns `true` if any diagnostic has severity [`DiagnosticSeverity::Error`].
    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.has_at_or_above(DiagnosticSeverity::Error)
    }

    /// Counts diagnostics with exact `severity`.
    #[must_use]
    pub fn count_by_severity(&self, severity: DiagnosticSeverity) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity() == severity)
            .count()
    }

    /// Returns a cloned report retaining only diagnostics with severity `>= min_severity`.
    #[must_use]
    pub fn filter_min_severity(&self, min_severity: DiagnosticSeverity) -> Self {
        Self {
            evaluated_at: self.evaluated_at,
            as_of: self.as_of,
            checked_symbols: self.checked_symbols.clone(),
            diagnostics: self
                .diagnostics
                .iter()
                .filter(|d| d.severity() >= min_severity)
                .cloned()
                .collect(),
        }
    }
}

/// Pure, offline validator orchestrating rule submodules across configured symbols.
pub(crate) struct SeriesValidator<'a, C> {
    cache: &'a C,
    today: NaiveDate,
    as_of: Option<DateTime<Utc>>,
}

impl<'a, C: MarketfeedCache> SeriesValidator<'a, C> {
    /// Runs the full pure validation pass over `symbols` (or all configured symbols when `None`).
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError`] on unknown symbol, cache failure, or arithmetic overflow.
    pub(crate) fn validate(
        cache: &'a C,
        registry: &SymbolRegistry,
        symbols: Option<&[String]>,
        now: DateTime<Utc>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<ValidationReport, SeriesError> {
        let targets: Vec<&SymbolConfig> = match symbols {
            Some(list) => {
                let mut out = Vec::with_capacity(list.len());
                for name in list {
                    out.push(registry.resolve(name)?);
                }
                out
            }
            None => registry.all_symbols().collect(),
        };

        let checked_symbols = targets.iter().map(|s| s.symbol.clone()).collect();
        let batch_request = Self::build_batch_request(&targets, as_of);
        let prefetched = PrefetchedCache::prefetch(cache, &batch_request)?;
        let mut diagnostics = Vec::new();
        let validator = SeriesValidator {
            cache: &prefetched,
            today: now.date_naive(),
            as_of,
        };

        for sym in targets {
            validator.check_symbol_series_integrity(sym, &mut diagnostics)?;
        }

        Ok(ValidationReport {
            evaluated_at: now,
            as_of,
            checked_symbols,
            diagnostics,
        })
    }

    fn build_batch_request(
        targets: &[&SymbolConfig],
        as_of: Option<DateTime<Utc>>,
    ) -> BatchCacheRequest {
        let mut request = BatchCacheRequest {
            as_of,
            ..BatchCacheRequest::default()
        };

        for sym in targets {
            if let Some(day) = &sym.day {
                for input in day
                    .sources
                    .iter()
                    .chain(day.validator.validate_sources.iter())
                {
                    match &input.source {
                        DaySourceKind::MarketstackEod { symbol, .. } => {
                            request.marketstack_symbols.insert(symbol.clone());
                        }
                        DaySourceKind::CoinmarketcapQuote { symbol, .. } => {
                            request.coinmarketcap_symbols.insert(symbol.clone());
                        }
                        DaySourceKind::Oxr { oxr_base, .. } => {
                            request.oxr_bases.insert(oxr_base.clone());
                        }
                        DaySourceKind::Xetra { source_key } => {
                            request.xetra_source_keys.insert(source_key.clone());
                        }
                        DaySourceKind::Investing { source_key } => {
                            request.investing_source_keys.insert(source_key.clone());
                        }
                        DaySourceKind::Manual { .. } => {}
                    }
                }
            }

            for event_cfg in [&sym.dividend, &sym.split].into_iter().flatten() {
                for input in event_cfg
                    .sources
                    .iter()
                    .chain(event_cfg.validator.validate_sources.iter())
                {
                    match &input.source {
                        EventSourceKind::MarketstackEod { symbol, .. } => {
                            request.marketstack_symbols.insert(symbol.clone());
                        }
                        EventSourceKind::Manual { .. } => {}
                    }
                }
            }
        }

        request
    }

    fn check_symbol_series_integrity(
        &self,
        sym: &SymbolConfig,
        out: &mut Vec<ValidationDiagnostic>,
    ) -> Result<(), SeriesError> {
        Self::check_symbol_config_hygiene(sym, out);

        let splits = project_split(self.cache, sym, None, self.as_of)?;
        let dividends = project_dividend(self.cache, sym, None, self.as_of)?;
        let day = project_day(self.cache, sym, &splits, None, self.as_of)?;

        out.extend(
            value_sanity::check_day_sources_value_sanity(self.cache, sym, self.as_of)?
                .into_iter()
                .map(|d| ValidationDiagnostic::new(&sym.symbol, SeriesTrack::Day, d)),
        );
        out.extend(
            dividend_vs_close::check_dividends_against_closes(day.iter(), dividends.iter())
                .into_iter()
                .map(|d| ValidationDiagnostic::new(&sym.symbol, SeriesTrack::Dividend, d)),
        );
        out.extend(
            currency::check_marketstack_currency_metadata(self.cache, sym, self.as_of)?
                .into_iter()
                .map(|d| ValidationDiagnostic::new(&sym.symbol, SeriesTrack::Day, d)),
        );

        if let Some(day_cfg) = &sym.day {
            let needs_unadjust = day_cfg
                .sources
                .iter()
                .chain(day_cfg.validator.validate_sources.iter())
                .any(|s| s.split_adjusted);
            let unadjust = if needs_unadjust && !splits.is_empty() {
                CumulativeFactorSchedule::from_unadjust_splits(&splits)?
            } else {
                CumulativeFactorSchedule::empty()
            };
            out.extend(
                cross_source::check_day_cross_sources(
                    self.cache, sym, &day, &unadjust, self.as_of,
                )?
                .into_iter()
                .map(|d| ValidationDiagnostic::new(&sym.symbol, SeriesTrack::Day, d)),
            );
            if let Some(max_age_window) = day_cfg.validator.max_age
                && let Some(diag) =
                    max_age::check_series_max_age(day.iter(), max_age_window, self.today)?
            {
                out.push(ValidationDiagnostic::new(
                    &sym.symbol,
                    SeriesTrack::Day,
                    diag,
                ));
            }
            if let Some(max_gap_days) = day_cfg.validator.max_gap_days {
                out.extend(
                    coverage_gap::check_daily_coverage_gaps(day.gaps(), max_gap_days)
                        .into_iter()
                        .map(|d| ValidationDiagnostic::new(&sym.symbol, SeriesTrack::Day, d)),
                );
            }
            if let Some(threshold) = day_cfg.validator.max_daily_change_ratio {
                let split_factors = AdjustmentCalculator::split_factors(&splits)?;
                let schedule = CumulativeFactorSchedule::from_factors(&split_factors)?;
                let split_adjusted_points = schedule.apply_iter(day.iter().map(Ok));
                out.extend(
                    price_cliff::check_split_adjusted_price_cliffs(
                        split_adjusted_points,
                        threshold,
                    )?
                    .into_iter()
                    .map(|d| ValidationDiagnostic::new(&sym.symbol, SeriesTrack::Day, d)),
                );
            }
        }

        if let Some(div_cfg) = &sym.dividend {
            self.check_event_track_integrity(
                &sym.symbol,
                SeriesTrack::Dividend,
                div_cfg,
                &dividends,
                out,
            )?;
        }
        if let Some(split_cfg) = &sym.split {
            self.check_event_track_integrity(
                &sym.symbol,
                SeriesTrack::Split,
                split_cfg,
                &splits,
                out,
            )?;
        }

        Ok(())
    }

    fn check_symbol_config_hygiene(sym: &SymbolConfig, out: &mut Vec<ValidationDiagnostic>) {
        if let Some(day) = &sym.day
            && let Some(diag) = config_hygiene::check_track_sources_non_empty(day.sources.len())
        {
            out.push(ValidationDiagnostic::new(
                &sym.symbol,
                SeriesTrack::Day,
                diag,
            ));
        }
        if let Some(div) = &sym.dividend
            && let Some(diag) = config_hygiene::check_track_sources_non_empty(div.sources.len())
        {
            out.push(ValidationDiagnostic::new(
                &sym.symbol,
                SeriesTrack::Dividend,
                diag,
            ));
        }
        if let Some(split) = &sym.split
            && let Some(diag) = config_hygiene::check_track_sources_non_empty(split.sources.len())
        {
            out.push(ValidationDiagnostic::new(
                &sym.symbol,
                SeriesTrack::Split,
                diag,
            ));
        }
    }

    fn check_event_track_integrity(
        &self,
        symbol: &str,
        track: SeriesTrack,
        cfg: &EventTrackConfig,
        series: &TimeSeries,
        out: &mut Vec<ValidationDiagnostic>,
    ) -> Result<(), SeriesError> {
        out.extend(
            value_sanity::check_event_sources_value_sanity(self.cache, track, cfg, self.as_of)?
                .into_iter()
                .map(|d| ValidationDiagnostic::new(symbol, track, d)),
        );
        out.extend(
            cross_source::check_event_cross_sources(self.cache, track, cfg, series, self.as_of)?
                .into_iter()
                .map(|d| ValidationDiagnostic::new(symbol, track, d)),
        );
        if let Some(max_age_window) = cfg.validator.max_age
            && let Some(diag) =
                max_age::check_series_max_age(series.iter(), max_age_window, self.today)?
        {
            out.push(ValidationDiagnostic::new(symbol, track, diag));
        }
        if let Some(rule) = cfg.validator.frequency
            && let Some(diag) =
                event_frequency::check_event_window_frequency(series.iter(), rule, self.today)?
        {
            out.push(ValidationDiagnostic::new(symbol, track, diag));
        }
        Ok(())
    }
}
