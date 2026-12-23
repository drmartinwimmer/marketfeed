use crate::config::SourceMode;
use crate::numeric::FloatExt;
use crate::series::SeriesPoint;
use crate::validation::RuleDiagnostic;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

/// Diagnostic emitted when a secondary (`validate` or `amend`) source value diverges from the
/// composed value beyond the configured relative tolerance.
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

/// Diagnostic emitted when a `validate` source has a point missing from the composed track.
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

/// Evaluates an aligned `(composed, incoming)` point pair from a streaming merge according to
/// `mode` and relative `tolerance`.
#[must_use]
pub(crate) fn check_cross_source_pair(
    pair: (Option<SeriesPoint>, Option<SeriesPoint>),
    mode: SourceMode,
    source_label: &str,
    tolerance: f64,
) -> Option<RuleDiagnostic> {
    match (mode, pair) {
        (SourceMode::Amend | SourceMode::Validate, (Some(composed), Some(incoming)))
            if !composed.value.approx_eq(incoming.value, tolerance) =>
        {
            Some(
                CrossSourceDiscrepancyDiagnostic {
                    date: composed.date,
                    source_label: source_label.to_string(),
                    composed_value: composed.value,
                    source_value: incoming.value,
                    relative_diff: composed.value.relative_diff(incoming.value),
                }
                .into(),
            )
        }
        (SourceMode::Validate, (None, Some(incoming))) => Some(
            CrossSourceMissingPointDiagnostic {
                date: incoming.date,
                source_label: source_label.to_string(),
                source_value: incoming.value,
            }
            .into(),
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::series::PointZip;
    use googletest::prelude::*;

    fn pt(day: u32, value: f64) -> Result<SeriesPoint, Box<dyn std::error::Error>> {
        let date = NaiveDate::from_ymd_opt(2025, 1, day).ok_or("date")?;
        Ok(SeriesPoint::new(date, value))
    }

    #[googletest::test]
    fn check_cross_source_streams_flags_discrepancy_and_missing_points()
    -> Result<(), Box<dyn std::error::Error>> {
        let composed = vec![pt(1, 100.0)?];
        let secondary = vec![pt(1, 125.0)?, pt(2, 110.0)?];

        let findings: Vec<RuleDiagnostic> =
            PointZip::new(composed.into_iter(), secondary.into_iter())
                .filter_map(|pair| {
                    check_cross_source_pair(pair, SourceMode::Validate, "manual", 0.01)
                })
                .collect();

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
