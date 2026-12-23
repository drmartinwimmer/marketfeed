use crate::series::SeriesPoint;
use chrono::NaiveDate;
use marketfeed_cache::DateRange;
use serde::{Deserialize, Serialize};

/// Sparse strictly ascending chronological event series (`dividend`, `split`, `adjustment`).
#[derive(Debug, Clone, PartialEq, Default, Deserialize, Serialize)]
pub struct EventSeries {
    /// Strictly ascending event observations.
    pub points: Vec<SeriesPoint>,
}

impl EventSeries {
    /// Constructs an empty [`EventSeries`].
    #[must_use]
    pub const fn empty() -> Self {
        Self { points: Vec::new() }
    }

    /// Constructs an [`EventSeries`] from chronologically sorted points.
    #[must_use]
    pub const fn new(points: Vec<SeriesPoint>) -> Self {
        Self { points }
    }

    /// Returns `true` if there are no events in this series.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// Returns the number of events in this series.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.points.len()
    }

    /// Iterates over all events in ascending chronological order.
    pub fn iter(&self) -> impl Iterator<Item = SeriesPoint> + '_ {
        self.points.iter().copied()
    }

    /// Returns the inclusive span between the first and last event dates, if non-empty.
    #[must_use]
    pub fn date_range(&self) -> Option<DateRange> {
        let first = self.points.first()?.date;
        let last = self.points.last()?.date;
        Some(DateRange {
            start: first,
            end: last,
        })
    }

    /// Returns the event value on exact `date`, if present.
    #[must_use]
    pub fn value_at(&self, date: NaiveDate) -> Option<f64> {
        let idx = self.points.binary_search_by_key(&date, |p| p.date).ok()?;
        self.points.get(idx).map(|p| p.value)
    }

    /// Returns a new [`EventSeries`] restricted to events within `range`.
    #[must_use]
    pub fn slice(&self, range: DateRange) -> Self {
        let points = self
            .points
            .iter()
            .copied()
            .filter(|p| p.date >= range.start && p.date <= range.end)
            .collect();
        Self { points }
    }
}
