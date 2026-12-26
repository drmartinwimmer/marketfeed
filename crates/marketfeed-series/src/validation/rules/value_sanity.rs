use crate::config::{EventTrackConfig, SymbolConfig};
use crate::error::SeriesError;
use crate::projection::sources::{day_source_label, event_source_label};
use crate::projection::{open_day_raw_pipeline, open_event_raw_pipeline};
use crate::series::{SeriesPoint, SeriesTrack};
use crate::validation::RuleDiagnostic;
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed_cache::MarketfeedCache;
use serde::{Deserialize, Serialize};

/// Diagnostic emitted when a `day` source reports a non-positive close price (`<= 0`).
#[derive(Debug, Clone, PartialEq, thiserror::Error, Deserialize, Serialize)]
#[error("non-positive close price {value} from {source_label} on {date}")]
pub struct NonPositivePriceDiagnostic {
    /// Calendar date of the observation.
    pub date: NaiveDate,
    /// Upstream or inline source label.
    pub source_label: String,
    /// Observed non-positive value.
    pub value: f64,
}

/// Diagnostic emitted when a `split` source reports a non-positive split ratio (`<= 0`).
#[derive(Debug, Clone, PartialEq, thiserror::Error, Deserialize, Serialize)]
#[error("non-positive split factor {value} from {source_label} on {date}")]
pub struct NonPositiveSplitDiagnostic {
    /// Calendar date of the split event.
    pub date: NaiveDate,
    /// Upstream or inline source label.
    pub source_label: String,
    /// Observed non-positive value.
    pub value: f64,
}

/// Diagnostic emitted when a `dividend` source reports a negative payout (`< 0`).
#[derive(Debug, Clone, PartialEq, thiserror::Error, Deserialize, Serialize)]
#[error("negative dividend {value} from {source_label} on {date}")]
pub struct NegativeDividendDiagnostic {
    /// Calendar date of the dividend event.
    pub date: NaiveDate,
    /// Upstream or inline source label.
    pub source_label: String,
    /// Observed negative value.
    pub value: f64,
}

/// Scans a raw `day` point iterator and flags every observation with `value <= 0.0`.
///
/// # Errors
///
/// Propagates any error yielded by `points`.
pub(crate) fn check_non_positive_prices(
    points: impl IntoIterator<Item = Result<SeriesPoint, SeriesError>>,
    source_label: &str,
) -> Result<Vec<NonPositivePriceDiagnostic>, SeriesError> {
    let mut findings = Vec::new();
    for item in points {
        let pt = item?;
        if pt.value <= 0.0 {
            findings.push(NonPositivePriceDiagnostic {
                date: pt.date,
                source_label: source_label.to_string(),
                value: pt.value,
            });
        }
    }
    Ok(findings)
}

/// Scans a raw `dividend` point iterator and flags every observation with `value < 0.0`.
///
/// # Errors
///
/// Propagates any error yielded by `points`.
pub(crate) fn check_negative_dividends(
    points: impl IntoIterator<Item = Result<SeriesPoint, SeriesError>>,
    source_label: &str,
) -> Result<Vec<NegativeDividendDiagnostic>, SeriesError> {
    let mut findings = Vec::new();
    for item in points {
        let pt = item?;
        if pt.value < 0.0 {
            findings.push(NegativeDividendDiagnostic {
                date: pt.date,
                source_label: source_label.to_string(),
                value: pt.value,
            });
        }
    }
    Ok(findings)
}

/// Scans a raw `split` point iterator and flags every observation with `value <= 0.0`.
///
/// # Errors
///
/// Propagates any error yielded by `points`.
pub(crate) fn check_non_positive_splits(
    points: impl IntoIterator<Item = Result<SeriesPoint, SeriesError>>,
    source_label: &str,
) -> Result<Vec<NonPositiveSplitDiagnostic>, SeriesError> {
    let mut findings = Vec::new();
    for item in points {
        let pt = item?;
        if pt.value <= 0.0 {
            findings.push(NonPositiveSplitDiagnostic {
                date: pt.date,
                source_label: source_label.to_string(),
                value: pt.value,
            });
        }
    }
    Ok(findings)
}

/// Runs non-positive price checks across all configured `day` sources and `validate_sources`.
///
/// # Errors
///
/// Returns [`SeriesError`] on cache read or numeric conversion failure.
pub(crate) fn check_day_sources_value_sanity<C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    as_of: Option<DateTime<Utc>>,
) -> Result<Vec<NonPositivePriceDiagnostic>, SeriesError> {
    let Some(day_cfg) = &symbol.day else {
        return Ok(Vec::new());
    };
    let mut findings = Vec::new();
    for input in day_cfg
        .sources
        .iter()
        .chain(day_cfg.validator.validate_sources.iter())
    {
        let label = day_source_label(&input.source);
        let (raw, _) = open_day_raw_pipeline(cache, symbol, input, None, as_of)?;
        findings.extend(check_non_positive_prices(raw, &label)?);
    }
    Ok(findings)
}

/// Runs numeric sanity checks across all configured `dividend` or `split` sources and
/// `validate_sources`.
///
/// # Errors
///
/// Returns [`SeriesError`] on cache read or numeric conversion failure.
pub(crate) fn check_event_sources_value_sanity<C: MarketfeedCache>(
    cache: &C,
    track: SeriesTrack,
    cfg: &EventTrackConfig,
    as_of: Option<DateTime<Utc>>,
) -> Result<Vec<RuleDiagnostic>, SeriesError> {
    let mut findings = Vec::new();
    for input in cfg
        .sources
        .iter()
        .chain(cfg.validator.validate_sources.iter())
    {
        let label = event_source_label(&input.source);
        let raw = open_event_raw_pipeline(cache, track, input, None, as_of)?;
        match track {
            SeriesTrack::Dividend => {
                findings.extend(
                    check_negative_dividends(raw, &label)?
                        .into_iter()
                        .map(RuleDiagnostic::from),
                );
            }
            SeriesTrack::Split => {
                findings.extend(
                    check_non_positive_splits(raw, &label)?
                        .into_iter()
                        .map(RuleDiagnostic::from),
                );
            }
            SeriesTrack::Day | SeriesTrack::Adjustment => {}
        }
    }
    Ok(findings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    #[googletest::test]
    fn check_value_sanity_rules_flag_non_positive_prices_splits_and_negative_dividends()
    -> Result<(), Box<dyn std::error::Error>> {
        let date = NaiveDate::from_ymd_opt(2025, 1, 2).ok_or("date")?;
        assert_that!(
            check_non_positive_prices([Ok(SeriesPoint::new(date, 0.0))], "src")?.len(),
            eq(1)
        );
        assert_that!(
            check_non_positive_splits([Ok(SeriesPoint::new(date, -2.0))], "src")?.len(),
            eq(1)
        );
        assert_that!(
            check_negative_dividends(
                [
                    Ok(SeriesPoint::new(date, 0.0)),
                    Ok(SeriesPoint::new(date, -0.5)),
                ],
                "src"
            )?
            .len(),
            eq(1)
        );
        Ok(())
    }
}
