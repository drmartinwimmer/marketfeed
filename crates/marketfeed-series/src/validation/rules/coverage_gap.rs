use marketfeed_cache::DateRange;
use serde::{Deserialize, Serialize};

/// Diagnostic emitted when a consecutive uncovered gap span exceeds `max_gap_days`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, Deserialize, Serialize)]
#[error(
    "uncovered gap of {gap_days} days ({}..={}) exceeds max_gap_days ({max_gap_days})",
    range.start,
    range.end
)]
pub struct CoverageGapExceededDiagnostic {
    /// Inclusive calendar span of the uncovered gap run.
    pub range: DateRange,
    /// Number of consecutive uncovered calendar days.
    pub gap_days: u32,
    /// Configured maximum allowed gap length.
    pub max_gap_days: u32,
}

/// Checks an iterator of uncovered [`DateRange`] gap spans in `O(spans)` time and flags every span
/// strictly longer than `max_gap_days`.
#[must_use]
pub(crate) fn check_daily_coverage_gaps(
    gaps: impl IntoIterator<Item = DateRange>,
    max_gap_days: u32,
) -> Vec<CoverageGapExceededDiagnostic> {
    gaps.into_iter()
        .filter_map(|range| {
            let days = range
                .end
                .signed_duration_since(range.start)
                .num_days()
                .checked_add(1)?;
            let gap_days = u32::try_from(days).ok()?;
            (gap_days > max_gap_days).then_some(CoverageGapExceededDiagnostic {
                range,
                gap_days,
                max_gap_days,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::series::{DailySeries, SeriesPoint};
    use chrono::NaiveDate;
    use googletest::prelude::*;

    fn d(year: i32, month: u32, day: u32) -> Result<NaiveDate, Box<dyn std::error::Error>> {
        NaiveDate::from_ymd_opt(year, month, day).ok_or_else(|| "invalid date".into())
    }

    #[googletest::test]
    fn check_coverage_gaps_reports_runs_exceeding_threshold_and_ignores_no_trading()
    -> Result<(), Box<dyn std::error::Error>> {
        let series = DailySeries::try_new(
            vec![
                SeriesPoint::new(d(2025, 1, 1)?, 100.0),
                SeriesPoint::new(d(2025, 1, 8)?, 101.0),
            ],
            vec![
                DateRange {
                    start: d(2025, 1, 1)?,
                    end: d(2025, 1, 4)?,
                },
                DateRange {
                    start: d(2025, 1, 8)?,
                    end: d(2025, 1, 8)?,
                },
            ],
        )?;

        let findings = check_daily_coverage_gaps(series.gaps(), 2);
        assert_that!(
            &findings,
            eq(&vec![CoverageGapExceededDiagnostic {
                range: DateRange {
                    start: d(2025, 1, 5)?,
                    end: d(2025, 1, 7)?,
                },
                gap_days: 3,
                max_gap_days: 2,
            }])
        );
        Ok(())
    }
}
