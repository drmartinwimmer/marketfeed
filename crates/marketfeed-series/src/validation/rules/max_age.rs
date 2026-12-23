use crate::config::TimeWindow;
use crate::error::SeriesError;
use crate::series::SeriesPoint;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

/// Diagnostic emitted when a track's latest observation is older than the configured `max_age`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, Deserialize, Serialize)]
#[error("latest observation {latest_date} is older than cutoff {cutoff_date}")]
pub struct MaxAgeExceededDiagnostic {
    /// Latest observation date present in the track.
    pub latest_date: NaiveDate,
    /// Earliest acceptable date given `now` and `max_age`.
    pub cutoff_date: NaiveDate,
}

/// Checks whether the latest observation yielded by `points` is older than `max_age` before
/// `today`.
///
/// # Errors
///
/// Returns [`SeriesError::DateArithmeticOverflow`] if subtracting `max_age` from `today` overflows.
pub(crate) fn check_series_max_age(
    points: impl IntoIterator<Item = SeriesPoint>,
    max_age: TimeWindow,
    today: NaiveDate,
) -> Result<Option<MaxAgeExceededDiagnostic>, SeriesError> {
    let Some(latest) = points.into_iter().last() else {
        return Ok(None);
    };
    let cutoff = max_age.cutoff_before(today)?;
    if latest.date < cutoff {
        Ok(Some(MaxAgeExceededDiagnostic {
            latest_date: latest.date,
            cutoff_date: cutoff,
        }))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    fn d(year: i32, month: u32, day: u32) -> Result<NaiveDate, Box<dyn std::error::Error>> {
        NaiveDate::from_ymd_opt(year, month, day).ok_or_else(|| "invalid date".into())
    }

    #[googletest::test]
    fn check_max_age_flags_stale_series_and_accepts_fresh_series()
    -> Result<(), Box<dyn std::error::Error>> {
        let points = [
            SeriesPoint::new(d(2025, 1, 1)?, 10.0),
            SeriesPoint::new(d(2025, 1, 5)?, 11.0),
        ];

        assert_that!(
            check_series_max_age(points.iter().copied(), TimeWindow::Days(7), d(2025, 1, 10)?)?,
            none()
        );
        assert_that!(
            check_series_max_age(points.iter().copied(), TimeWindow::Days(7), d(2025, 1, 20)?)?,
            some(eq(MaxAgeExceededDiagnostic {
                latest_date: d(2025, 1, 5)?,
                cutoff_date: d(2025, 1, 13)?,
            }))
        );
        Ok(())
    }
}
