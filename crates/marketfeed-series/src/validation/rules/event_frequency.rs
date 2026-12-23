use crate::config::EventFrequencyRule;
use crate::error::SeriesError;
use crate::series::SeriesPoint;
use chrono::NaiveDate;
use marketfeed_cache::DateRange;
use serde::{Deserialize, Serialize};

/// Diagnostic emitted when an event track's count within a trailing window falls outside
/// configured `[min_events, max_events]` bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, Deserialize, Serialize)]
#[error(
    "recorded {observed} event(s) in {}..={} (expected min={min_events:?}, max={max_events:?})",
    range.start,
    range.end
)]
pub struct EventFrequencyOutOfBoundsDiagnostic {
    /// Inclusive trailing window evaluated.
    pub range: DateRange,
    /// Observed event count within `range`.
    pub observed: usize,
    /// Optional configured minimum event count.
    pub min_events: Option<usize>,
    /// Optional configured maximum event count.
    pub max_events: Option<usize>,
}

/// Counts events yielded by `events` within `rule.window` ending on `today` and flags counts
/// outside `[min_events, max_events]`.
///
/// # Errors
///
/// Returns [`SeriesError::DateArithmeticOverflow`] if subtracting `rule.window` from `today`
/// overflows.
pub(crate) fn check_event_window_frequency(
    events: impl IntoIterator<Item = SeriesPoint>,
    rule: EventFrequencyRule,
    today: NaiveDate,
) -> Result<Option<EventFrequencyOutOfBoundsDiagnostic>, SeriesError> {
    let start = rule.window.cutoff_before(today)?;
    let observed = events
        .into_iter()
        .filter(|p| p.date >= start && p.date <= today)
        .count();
    let below_min = rule.min_events.is_some_and(|min| observed < min);
    let above_max = rule.max_events.is_some_and(|max| observed > max);
    if below_min || above_max {
        Ok(Some(EventFrequencyOutOfBoundsDiagnostic {
            range: DateRange { start, end: today },
            observed,
            min_events: rule.min_events,
            max_events: rule.max_events,
        }))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TimeWindow;
    use googletest::prelude::*;

    fn pt(day: u32) -> Result<SeriesPoint, Box<dyn std::error::Error>> {
        let date = NaiveDate::from_ymd_opt(2025, 1, day).ok_or("date")?;
        Ok(SeriesPoint::new(date, 1.0))
    }

    #[googletest::test]
    fn check_event_frequency_flags_below_min_and_above_max()
    -> Result<(), Box<dyn std::error::Error>> {
        let today = NaiveDate::from_ymd_opt(2025, 1, 20).ok_or("date")?;
        let rule = EventFrequencyRule {
            window: TimeWindow::Days(30),
            min_events: Some(2),
            max_events: Some(3),
        };

        assert_that!(
            check_event_window_frequency([pt(5)?], rule, today)?,
            some(pat!(EventFrequencyOutOfBoundsDiagnostic {
                observed: eq(1),
                ..
            }))
        );
        assert_that!(
            check_event_window_frequency([pt(5)?, pt(10)?], rule, today)?,
            none()
        );
        assert_that!(
            check_event_window_frequency([pt(1)?, pt(5)?, pt(10)?, pt(15)?], rule, today)?,
            some(pat!(EventFrequencyOutOfBoundsDiagnostic {
                observed: eq(4),
                ..
            }))
        );
        Ok(())
    }
}
