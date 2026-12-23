use crate::series::{SeriesPoint, SeriesTrack};
use crate::validation::RuleDiagnostic;
use chrono::NaiveDate;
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

/// Checks a single observation against its track's numeric validity invariant.
#[must_use]
pub(crate) fn check_track_point_value(
    track: SeriesTrack,
    point: SeriesPoint,
    source_label: &str,
) -> Option<RuleDiagnostic> {
    match track {
        SeriesTrack::Day if point.value <= 0.0 => Some(
            NonPositivePriceDiagnostic {
                date: point.date,
                source_label: source_label.to_string(),
                value: point.value,
            }
            .into(),
        ),
        SeriesTrack::Dividend if point.value < 0.0 => Some(
            NegativeDividendDiagnostic {
                date: point.date,
                source_label: source_label.to_string(),
                value: point.value,
            }
            .into(),
        ),
        SeriesTrack::Split if point.value <= 0.0 => Some(
            NonPositiveSplitDiagnostic {
                date: point.date,
                source_label: source_label.to_string(),
                value: point.value,
            }
            .into(),
        ),
        SeriesTrack::Day | SeriesTrack::Dividend | SeriesTrack::Split | SeriesTrack::Adjustment => {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    #[googletest::test]
    fn check_point_value_flags_non_positive_prices_splits_and_negative_dividends()
    -> Result<(), Box<dyn std::error::Error>> {
        let date = NaiveDate::from_ymd_opt(2025, 1, 2).ok_or("date")?;
        assert_that!(
            check_track_point_value(SeriesTrack::Day, SeriesPoint::new(date, 0.0), "src"),
            some(pat!(RuleDiagnostic::NonPositivePrice(_)))
        );
        assert_that!(
            check_track_point_value(SeriesTrack::Split, SeriesPoint::new(date, -2.0), "src"),
            some(pat!(RuleDiagnostic::NonPositiveSplit(_)))
        );
        assert_that!(
            check_track_point_value(SeriesTrack::Dividend, SeriesPoint::new(date, -0.5), "src"),
            some(pat!(RuleDiagnostic::NegativeDividend(_)))
        );
        assert_that!(
            check_track_point_value(SeriesTrack::Dividend, SeriesPoint::new(date, 0.0), "src"),
            none()
        );
        Ok(())
    }
}
