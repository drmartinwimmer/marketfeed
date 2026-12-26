use crate::adjustment::CumulativeFactorSchedule;
use crate::config::{
    DEFAULT_DISCREPANCY_TOLERANCE, EventSourceInputConfig, EventTrackConfig, SymbolConfig,
};
use crate::error::SeriesError;
use crate::numeric::FloatExt;
use crate::projection::sources::{day_source_label, event_source_label};
use crate::projection::{open_day_pipeline, open_dividend_pipeline, open_split_pipeline};
use crate::series::{DailySeries, SeriesPoint, SeriesTrack, TimeSeries};
use crate::validation::RuleDiagnostic;
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed_cache::MarketfeedCache;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// Diagnostic emitted when a secondary or reference source value diverges from the composed value
/// beyond the configured relative tolerance.
#[derive(Debug, Clone, PartialEq, thiserror::Error, Deserialize, Serialize)]
#[error(
    "source {source_label} value {source_value} differs from composed {composed_value} on {date} ({:.2}%)",
    relative_diff * 100.0
)]
pub struct CrossSourceDiscrepancyDiagnostic {
    /// Calendar date of the mismatch.
    pub date: NaiveDate,
    /// Secondary source identifier.
    pub source_label: String,
    /// Value present in the composed track.
    pub composed_value: f64,
    /// Value reported by the secondary source.
    pub source_value: f64,
    /// Relative difference between the two values.
    pub relative_diff: f64,
}

/// Diagnostic emitted when a `validate_sources` entry has a point missing from the composed track.
#[derive(Debug, Clone, PartialEq, thiserror::Error, Deserialize, Serialize)]
#[error(
    "validation source {source_label} has value {source_value} on {date} missing from composed track"
)]
pub struct CrossSourceMissingPointDiagnostic {
    /// Calendar date missing from the composed track.
    pub date: NaiveDate,
    /// Validation source identifier.
    pub source_label: String,
    /// Value present in the validation source.
    pub source_value: f64,
}

/// Controls whether points absent from the composed baseline are flagged as missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CrossCheckPolicy {
    /// Check value agreement on overlapping dates only (for lower-priority contributing sources).
    OverlapOnly,
    /// Check value agreement AND flag points absent from the composed baseline (for
    /// `validate_sources`).
    RequirePresence,
}

/// Compares an ascending secondary `incoming` stream against an ascending `composed` baseline
/// stream according to `policy` and relative `tolerance`.
///
/// # Errors
///
/// Propagates any error yielded by `incoming`.
pub(crate) fn check_stream_against_composed(
    composed: impl IntoIterator<Item = SeriesPoint>,
    incoming: impl IntoIterator<Item = Result<SeriesPoint, SeriesError>>,
    policy: CrossCheckPolicy,
    source_label: &str,
    tolerance: f64,
) -> Result<Vec<RuleDiagnostic>, SeriesError> {
    let mut comp_iter = composed.into_iter().peekable();
    let mut findings = Vec::new();

    for item in incoming {
        let inc = item?;
        while comp_iter.peek().is_some_and(|c| c.date < inc.date) {
            let _ = comp_iter.next();
        }
        match comp_iter.peek().copied() {
            Some(comp) if comp.date.cmp(&inc.date) == Ordering::Equal => {
                let _ = comp_iter.next();
                if !comp.value.approx_eq(inc.value, tolerance) {
                    findings.push(
                        CrossSourceDiscrepancyDiagnostic {
                            date: inc.date,
                            source_label: source_label.to_string(),
                            composed_value: comp.value,
                            source_value: inc.value,
                            relative_diff: comp.value.relative_diff(inc.value),
                        }
                        .into(),
                    );
                }
            }
            _ => {
                if policy == CrossCheckPolicy::RequirePresence {
                    findings.push(
                        CrossSourceMissingPointDiagnostic {
                            date: inc.date,
                            source_label: source_label.to_string(),
                            source_value: inc.value,
                        }
                        .into(),
                    );
                }
            }
        }
    }

    Ok(findings)
}

/// Checks lower-priority contributing sources (overlapping dates) and `validate_sources`
/// (overlapping dates + missing points) on a symbol's `day` track directly against `composed_day`.
///
/// Because contributing sources use strict first-wins priority, any date covered by a
/// higher-priority source already carries that higher-priority value in `composed_day`.
///
/// # Errors
///
/// Returns [`SeriesError`] on cache read or numeric conversion failure.
pub(crate) fn check_day_cross_sources<C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    composed_day: &DailySeries,
    unadjust_schedule: &CumulativeFactorSchedule,
    as_of: Option<DateTime<Utc>>,
) -> Result<Vec<RuleDiagnostic>, SeriesError> {
    let Some(day_cfg) = &symbol.day else {
        return Ok(Vec::new());
    };
    let tolerance = day_cfg
        .validator
        .discrepancy_tolerance
        .unwrap_or(DEFAULT_DISCREPANCY_TOLERANCE);

    let mut findings = Vec::new();

    for input in day_cfg.sources.iter().skip(1) {
        let label = day_source_label(&input.source);
        let (incoming, _) =
            open_day_pipeline(cache, symbol, input, None, as_of, unadjust_schedule)?;
        findings.extend(check_stream_against_composed(
            composed_day.iter(),
            incoming,
            CrossCheckPolicy::OverlapOnly,
            &label,
            tolerance,
        )?);
    }

    for input in &day_cfg.validator.validate_sources {
        let label = day_source_label(&input.source);
        let (incoming, _) =
            open_day_pipeline(cache, symbol, input, None, as_of, unadjust_schedule)?;
        findings.extend(check_stream_against_composed(
            composed_day.iter(),
            incoming,
            CrossCheckPolicy::RequirePresence,
            &label,
            tolerance,
        )?);
    }

    Ok(findings)
}

/// Checks lower-priority contributing sources and `validate_sources` on a symbol's `dividend` or
/// `split` track against `composed`.
///
/// # Errors
///
/// Returns [`SeriesError`] on cache read or numeric conversion failure.
pub(crate) fn check_event_cross_sources<C: MarketfeedCache>(
    cache: &C,
    track: SeriesTrack,
    cfg: &EventTrackConfig,
    composed: &TimeSeries,
    as_of: Option<DateTime<Utc>>,
) -> Result<Vec<RuleDiagnostic>, SeriesError> {
    let tolerance = cfg
        .validator
        .discrepancy_tolerance
        .unwrap_or(DEFAULT_DISCREPANCY_TOLERANCE);

    let mut findings = Vec::new();

    for input in cfg.sources.iter().skip(1) {
        findings.extend(check_single_event_source(
            cache,
            track,
            input,
            composed,
            CrossCheckPolicy::OverlapOnly,
            tolerance,
            as_of,
        )?);
    }

    for input in &cfg.validator.validate_sources {
        findings.extend(check_single_event_source(
            cache,
            track,
            input,
            composed,
            CrossCheckPolicy::RequirePresence,
            tolerance,
            as_of,
        )?);
    }

    Ok(findings)
}

fn check_single_event_source<C: MarketfeedCache>(
    cache: &C,
    track: SeriesTrack,
    input: &EventSourceInputConfig,
    composed: &TimeSeries,
    policy: CrossCheckPolicy,
    tolerance: f64,
    as_of: Option<DateTime<Utc>>,
) -> Result<Vec<RuleDiagnostic>, SeriesError> {
    let label = event_source_label(&input.source);
    match track {
        SeriesTrack::Dividend => {
            let incoming = open_dividend_pipeline(cache, input, None, as_of)?;
            check_stream_against_composed(composed.iter(), incoming, policy, &label, tolerance)
        }
        SeriesTrack::Split => {
            let incoming = open_split_pipeline(cache, input, None, as_of)?;
            check_stream_against_composed(composed.iter(), incoming, policy, &label, tolerance)
        }
        SeriesTrack::Day | SeriesTrack::Adjustment => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    fn pt(day: u32, value: f64) -> Result<SeriesPoint, Box<dyn std::error::Error>> {
        let date = NaiveDate::from_ymd_opt(2025, 1, day).ok_or("date")?;
        Ok(SeriesPoint::new(date, value))
    }

    #[googletest::test]
    fn check_cross_source_streams_flags_discrepancy_and_missing_points()
    -> Result<(), Box<dyn std::error::Error>> {
        let composed = [pt(1, 100.0)?];
        let secondary = [Ok(pt(1, 125.0)?), Ok(pt(2, 110.0)?)];

        let findings = check_stream_against_composed(
            composed,
            secondary,
            CrossCheckPolicy::RequirePresence,
            "manual",
            0.01,
        )?;

        assert_that!(findings.len(), eq(2));
        assert_that!(
            findings.first(),
            some(pat!(RuleDiagnostic::CrossSourceDiscrepancy(_)))
        );
        assert_that!(
            findings.get(1),
            some(pat!(RuleDiagnostic::CrossSourceMissingPoint(_)))
        );
        Ok(())
    }
}
