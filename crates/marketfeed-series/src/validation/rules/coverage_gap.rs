use crate::series::DaySlot;
use chrono::NaiveDate;
use marketfeed_cache::DateRange;
use serde::{Deserialize, Serialize};

/// Diagnostic emitted when a consecutive run of [`DaySlot::Gap`] days exceeds `max_gap_days`.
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

/// Scans a chronological `(NaiveDate, DaySlot)` iterator for consecutive [`DaySlot::Gap`] runs
/// exceeding `max_gap_days`.
#[must_use]
pub(crate) fn check_daily_coverage_gaps(
    slots: impl IntoIterator<Item = (NaiveDate, DaySlot)>,
    max_gap_days: u32,
) -> Vec<CoverageGapExceededDiagnostic> {
    let mut findings = Vec::new();
    let mut current_run: Option<(NaiveDate, NaiveDate, u32)> = None;

    for (date, slot) in slots {
        if slot.is_gap() {
            current_run = Some(match current_run {
                Some((start, _, len)) => (start, date, len.saturating_add(1)),
                None => (date, date, 1),
            });
        } else if let Some(diag) = finalize_gap_run(current_run.take(), max_gap_days) {
            findings.push(diag);
        }
    }

    if let Some(diag) = finalize_gap_run(current_run.take(), max_gap_days) {
        findings.push(diag);
    }
    findings
}

fn finalize_gap_run(
    run: Option<(NaiveDate, NaiveDate, u32)>,
    max_gap_days: u32,
) -> Option<CoverageGapExceededDiagnostic> {
    let (start, end, gap_days) = run?;
    (gap_days > max_gap_days).then_some(CoverageGapExceededDiagnostic {
        range: DateRange { start, end },
        gap_days,
        max_gap_days,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::series::DailySeries;
    use googletest::prelude::*;

    fn d(year: i32, month: u32, day: u32) -> Result<NaiveDate, Box<dyn std::error::Error>> {
        NaiveDate::from_ymd_opt(year, month, day).ok_or_else(|| "invalid date".into())
    }

    #[googletest::test]
    fn check_coverage_gaps_reports_runs_exceeding_threshold_and_ignores_no_trading()
    -> Result<(), Box<dyn std::error::Error>> {
        let series = DailySeries::new(
            d(2025, 1, 1)?,
            vec![
                DaySlot::Present(100.0),
                DaySlot::NoTrading,
                DaySlot::NoTrading,
                DaySlot::NoTrading,
                DaySlot::Gap,
                DaySlot::Gap,
                DaySlot::Gap,
                DaySlot::Present(101.0),
            ],
        );

        let findings = check_daily_coverage_gaps(series.iter(), 2);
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
