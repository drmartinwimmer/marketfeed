use crate::series::{PointZip, SeriesPoint};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

/// Diagnostic emitted when a dividend payout is greater than or equal to the unadjusted close
/// price on the same date.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error, Deserialize, Serialize)]
#[error("dividend {dividend} >= unadjusted close {close} on {date}")]
pub struct DividendExceedsCloseDiagnostic {
    /// Ex-dividend calendar date.
    pub date: NaiveDate,
    /// Dividend payout amount.
    pub dividend: f64,
    /// Unadjusted close price on `date`.
    pub close: f64,
}

/// Zips ascending `day_closes` and `dividends` iterators to flag any date where
/// `dividend >= close`.
#[must_use]
pub(crate) fn check_dividends_against_closes(
    day_closes: impl IntoIterator<Item = SeriesPoint>,
    dividends: impl IntoIterator<Item = SeriesPoint>,
) -> Vec<DividendExceedsCloseDiagnostic> {
    PointZip::new(day_closes.into_iter(), dividends.into_iter())
        .filter_map(|pair| match pair {
            (Some(close), Some(div)) if div.value >= close.value => {
                Some(DividendExceedsCloseDiagnostic {
                    date: div.date,
                    dividend: div.value,
                    close: close.value,
                })
            }
            _ => None,
        })
        .collect()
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
    fn check_dividends_against_closes_flags_excessive_payouts()
    -> Result<(), Box<dyn std::error::Error>> {
        let closes = vec![pt(1, 100.0)?, pt(2, 20.0)?];
        let divs = vec![pt(1, 5.0)?, pt(2, 25.0)?];
        let findings = check_dividends_against_closes(closes, divs);
        assert_that!(
            &findings,
            eq(&vec![DividendExceedsCloseDiagnostic {
                date: NaiveDate::from_ymd_opt(2025, 1, 2).ok_or("date")?,
                dividend: 25.0,
                close: 20.0,
            }])
        );
        Ok(())
    }
}
