mod diagnostic;
pub(crate) mod rules;

pub use diagnostic::{DiagnosticCode, DiagnosticSeverity, RuleDiagnostic, ValidationDiagnostic};
pub use rules::{
    CoverageGapExceededDiagnostic, CrossSourceDiscrepancyDiagnostic,
    CrossSourceMissingPointDiagnostic, CurrencyMismatchDiagnostic, DividendExceedsCloseDiagnostic,
    EmptySourcesDiagnostic, EventFrequencyOutOfBoundsDiagnostic, MaxAgeExceededDiagnostic,
    NegativeDividendDiagnostic, NonContributingFirstSourceDiagnostic, NonPositivePriceDiagnostic,
    NonPositiveSplitDiagnostic, PriceCliffDiagnostic,
};

use crate::adjustment::{AdjustmentCalculator, CumulativeFactorSchedule};
use crate::config::{EventValidatorConfig, SymbolConfig};
use crate::error::SeriesError;
use crate::projection::{
    project_day_validated, project_dividend_validated, project_split_validated,
};
use crate::registry::SymbolRegistry;
use crate::series::{EventSeries, SeriesTrack};
use crate::validation::rules::{
    config_hygiene, coverage_gap, currency, dividend_vs_close, event_frequency, max_age,
    price_cliff,
};
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed_cache::MarketfeedCache;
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
pub(crate) struct SeriesValidator;

impl SeriesValidator {
    /// Runs the full pure validation pass over `symbols` (or all configured symbols when `None`).
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError`] on unknown symbol, cache failure, or arithmetic overflow.
    pub(crate) fn validate<C: MarketfeedCache>(
        cache: &C,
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
        let mut diagnostics = Vec::new();
        let today = now.date_naive();

        for sym in targets {
            Self::check_symbol_series_integrity(cache, sym, today, as_of, &mut diagnostics)?;
        }

        Ok(ValidationReport {
            evaluated_at: now,
            as_of,
            checked_symbols,
            diagnostics,
        })
    }

    fn check_symbol_series_integrity<C: MarketfeedCache>(
        cache: &C,
        sym: &SymbolConfig,
        today: NaiveDate,
        as_of: Option<DateTime<Utc>>,
        out: &mut Vec<ValidationDiagnostic>,
    ) -> Result<(), SeriesError> {
        Self::check_symbol_config_hygiene(sym, out);

        let splits = project_split_validated(cache, sym, as_of, out)?;
        let dividends = project_dividend_validated(cache, sym, as_of, out)?;
        let day = project_day_validated(cache, sym, &splits, as_of, out)?;

        out.extend(
            dividend_vs_close::check_dividends_against_closes(day.present_iter(), dividends.iter())
                .into_iter()
                .map(|d| ValidationDiagnostic::new(&sym.symbol, SeriesTrack::Dividend, d)),
        );

        out.extend(
            currency::check_marketstack_currency_metadata(cache, sym, as_of)?
                .into_iter()
                .map(|d| ValidationDiagnostic::new(&sym.symbol, SeriesTrack::Day, d)),
        );

        if let Some(day_cfg) = &sym.day {
            if let Some(max_age_window) = day_cfg.validator.max_age
                && let Some(diag) =
                    max_age::check_series_max_age(day.present_iter(), max_age_window, today)?
            {
                out.push(ValidationDiagnostic::new(
                    &sym.symbol,
                    SeriesTrack::Day,
                    diag,
                ));
            }
            if let Some(max_gap_days) = day_cfg.validator.max_gap_days {
                out.extend(
                    coverage_gap::check_daily_coverage_gaps(day.iter(), max_gap_days)
                        .into_iter()
                        .map(|d| ValidationDiagnostic::new(&sym.symbol, SeriesTrack::Day, d)),
                );
            }
            if let Some(threshold) = day_cfg.validator.max_daily_change_ratio {
                let split_factors = AdjustmentCalculator::split_factors(&splits)?;
                let schedule = CumulativeFactorSchedule::from_factors(&split_factors)?;
                let split_adjusted_points = schedule.apply_iter(day.present_iter().map(Ok));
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
            Self::check_event_track_rules(
                &sym.symbol,
                SeriesTrack::Dividend,
                &dividends,
                &div_cfg.validator,
                today,
                out,
            )?;
        }
        if let Some(split_cfg) = &sym.split {
            Self::check_event_track_rules(
                &sym.symbol,
                SeriesTrack::Split,
                &splits,
                &split_cfg.validator,
                today,
                out,
            )?;
        }

        Ok(())
    }

    fn check_symbol_config_hygiene(sym: &SymbolConfig, out: &mut Vec<ValidationDiagnostic>) {
        if let Some(day) = &sym.day
            && let Some(kind) =
                config_hygiene::check_track_source_modes(day.sources.iter().map(|s| s.mode))
        {
            out.push(ValidationDiagnostic::new(
                &sym.symbol,
                SeriesTrack::Day,
                kind,
            ));
        }
        if let Some(div) = &sym.dividend
            && let Some(kind) =
                config_hygiene::check_track_source_modes(div.sources.iter().map(|s| s.mode))
        {
            out.push(ValidationDiagnostic::new(
                &sym.symbol,
                SeriesTrack::Dividend,
                kind,
            ));
        }
        if let Some(split) = &sym.split
            && let Some(kind) =
                config_hygiene::check_track_source_modes(split.sources.iter().map(|s| s.mode))
        {
            out.push(ValidationDiagnostic::new(
                &sym.symbol,
                SeriesTrack::Split,
                kind,
            ));
        }
    }

    fn check_event_track_rules(
        symbol: &str,
        track: SeriesTrack,
        series: &EventSeries,
        validator: &EventValidatorConfig,
        today: NaiveDate,
        out: &mut Vec<ValidationDiagnostic>,
    ) -> Result<(), SeriesError> {
        if let Some(max_age_window) = validator.max_age
            && let Some(diag) = max_age::check_series_max_age(series.iter(), max_age_window, today)?
        {
            out.push(ValidationDiagnostic::new(symbol, track, diag));
        }
        if let Some(rule) = validator.frequency
            && let Some(diag) =
                event_frequency::check_event_window_frequency(series.iter(), rule, today)?
        {
            out.push(ValidationDiagnostic::new(symbol, track, diag));
        }
        Ok(())
    }
}
