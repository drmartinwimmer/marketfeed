mod daily;
mod event;
mod zip;

pub use daily::{DailySeries, DaySlot, Granularity, ResampleAnchor};
pub use event::EventSeries;
pub(crate) use zip::PointZip;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use strum::{AsRefStr, Display, EnumString};

/// Identifies one of the four tracks modeled for a configured symbol.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Deserialize,
    Serialize,
    AsRefStr,
    Display,
    EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum SeriesTrack {
    /// Dense daily closing price track.
    Day,
    /// Sparse per-share dividend event track.
    Dividend,
    /// Sparse stock split ratio event track.
    Split,
    /// Derived backward-propagated multiplicative adjustment factor track.
    Adjustment,
}

/// Single chronological `(date, value)` observation.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
pub struct SeriesPoint {
    /// Calendar date of the observation.
    pub date: NaiveDate,
    /// Finite floating-point value.
    pub value: f64,
}

impl SeriesPoint {
    /// Creates a new [`SeriesPoint`].
    #[must_use]
    pub const fn new(date: NaiveDate, value: f64) -> Self {
        Self { date, value }
    }
}
