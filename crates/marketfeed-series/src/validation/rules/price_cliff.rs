use crate::error::SeriesError;
use crate::series::SeriesPoint;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

/// Diagnostic emitted when a split-adjusted single-day relative price move exceeds the configured
/// threshold.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error, Deserialize, Serialize)]
#[error(
    "split-adjusted price moved {:.2}% from {previous_price} ({previous_date}) to {current_price} ({date})",
    change_ratio * 100.0
)]
pub struct PriceCliffDiagnostic {
    /// Calendar date on which the cliff occurred.
    pub date: NaiveDate,
    /// Previous trading date.
    pub previous_date: NaiveDate,
    /// Split-adjusted price on `previous_date`.
    pub previous_price: f64,
    /// Split-adjusted price on `date`.
    pub current_price: f64,
    /// Observed relative move `|current - previous| / previous`.
    pub change_ratio: f64,
    /// Configured maximum change ratio.
    pub threshold: f64,
}

/// Scans an ascending stream of split-adjusted [`SeriesPoint`]s for single-step relative moves
/// exceeding `threshold`.
///
/// # Errors
///
/// Propagates any error yielded by `points`.
pub(crate) fn check_split_adjusted_price_cliffs(
    points: impl IntoIterator<Item = Result<SeriesPoint, SeriesError>>,
    threshold: f64,
) -> Result<Vec<PriceCliffDiagnostic>, SeriesError> {
    let mut findings = Vec::new();
    let mut prev: Option<SeriesPoint> = None;

    for item in points {
        let pt = item?;
        if let Some(prev_pt) = prev
            && prev_pt.value > 0.0
        {
            let change_ratio = (pt.value - prev_pt.value).abs() / prev_pt.value;
            if change_ratio > threshold {
                findings.push(PriceCliffDiagnostic {
                    date: pt.date,
                    previous_date: prev_pt.date,
                    previous_price: prev_pt.value,
                    current_price: pt.value,
                    change_ratio,
                    threshold,
                });
            }
        }
        prev = Some(pt);
    }

    Ok(findings)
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
    fn check_price_cliffs_detects_moves_beyond_threshold() -> Result<(), Box<dyn std::error::Error>>
    {
        let points = vec![Ok(pt(1, 100.0)?), Ok(pt(2, 105.0)?), Ok(pt(3, 42.0)?)];
        let findings = check_split_adjusted_price_cliffs(points, 0.5)?;
        assert_that!(findings.len(), eq(1));
        assert_that!(
            findings.first().map(|f| f.date),
            some(eq(NaiveDate::from_ymd_opt(2025, 1, 3).ok_or("date")?))
        );
        Ok(())
    }
}
