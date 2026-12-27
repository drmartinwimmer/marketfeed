use crate::series::SeriesTrack;
use chrono::NaiveDate;
use marketfeed_cache::CacheError;
use rust_decimal::Decimal;
use std::io;
use std::path::PathBuf;

/// Errors returned by `marketfeed-series` configuration, composition, FX conversion, and
/// validation operations.
#[derive(Debug, thiserror::Error)]
pub enum SeriesError {
    /// Underlying cache read error.
    #[error(transparent)]
    Cache(#[from] CacheError),

    /// Filesystem I/O failure when reading declarative configuration files.
    #[error("I/O error reading '{path}': {source}")]
    Io {
        /// Path that failed to read.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: io::Error,
    },

    /// Could not determine the default user configuration directory.
    #[error("could not determine default user configuration directory for marketfeed series")]
    DefaultDirUnavailable,

    /// JSON deserialization failure when parsing a declarative configuration file.
    #[error("failed to parse series config '{path}' as JSON: {source}")]
    Json {
        /// Path of the malformed JSON file.
        path: PathBuf,
        /// Underlying JSON error.
        #[source]
        source: serde_json::Error,
    },

    /// Configured symbol identifier is empty or whitespace-only.
    #[error("symbol identifier must not be empty")]
    EmptySymbol,

    /// Configured alias or display label is empty or whitespace-only.
    #[error("alias for symbol `{symbol}` must not be empty")]
    EmptyAlias {
        /// Canonical symbol that declared the empty alias.
        symbol: String,
    },

    /// Configured relative time window has a zero count.
    #[error("time window count must be greater than zero")]
    ZeroTimeWindow,

    /// Configured `max_daily_change_ratio` is non-finite or non-positive.
    #[error("symbol `{symbol}` day max_daily_change_ratio ({value}) must be finite and > 0")]
    InvalidMaxDailyChangeRatio {
        /// Canonical symbol name.
        symbol: String,
        /// Invalid ratio value.
        value: f64,
    },

    /// Configured `discrepancy_tolerance` is non-finite or negative.
    #[error("symbol `{symbol}` {track} discrepancy_tolerance ({value}) must be finite and >= 0")]
    InvalidDiscrepancyTolerance {
        /// Canonical symbol name.
        symbol: String,
        /// Track carrying the invalid tolerance.
        track: SeriesTrack,
        /// Invalid tolerance value.
        value: f64,
    },

    /// Configured event frequency bounds have `min_events > max_events`.
    #[error(
        "symbol `{symbol}` {track} frequency min_events ({min_events}) exceeds max_events ({max_events})"
    )]
    InvalidEventFrequencyBounds {
        /// Canonical symbol name.
        symbol: String,
        /// Track carrying the invalid frequency bounds.
        track: SeriesTrack,
        /// Configured minimum bound.
        min_events: usize,
        /// Configured maximum bound.
        max_events: usize,
    },

    /// Configured source `scale` factor is non-finite or non-positive.
    #[error("symbol `{symbol}` scale ({value}) must be finite and > 0")]
    InvalidScale {
        /// Canonical symbol name.
        symbol: String,
        /// Invalid scale factor.
        value: f64,
    },

    /// Configured manual point contains a non-finite float (`NaN` or `±∞`).
    #[error("manual point value ({value}) for `{symbol}` on {date} must be finite")]
    NonFiniteManualValue {
        /// Canonical symbol name.
        symbol: String,
        /// Calendar date of the manual entry.
        date: NaiveDate,
        /// Non-finite value.
        value: f64,
    },

    /// Registry capacity exceeded the maximum number of internal symbol IDs (`u16::MAX`).
    #[error(
        "too many configured symbols ({count}): maximum supported is {}",
        u16::MAX
    )]
    TooManySymbols {
        /// Number of symbols encountered.
        count: usize,
    },

    /// Requested symbol or alias is not registered in the active series configuration.
    #[error("unknown symbol `{symbol}`")]
    UnknownSymbol {
        /// Unrecognized symbol or alias.
        symbol: String,
    },

    /// Canonical symbol is defined more than once across configuration files.
    #[error("duplicate symbol definition `{symbol}`")]
    DuplicateSymbol {
        /// Conflicting canonical symbol name.
        symbol: String,
    },

    /// Alias or display label collides with an existing symbol or alias.
    #[error("alias `{alias}` for `{conflicting}` collides with existing symbol `{existing}`")]
    DuplicateAlias {
        /// Colliding alias or display label.
        alias: String,
        /// Canonical symbol that already claimed `alias`.
        existing: String,
        /// Canonical symbol attempting to claim `alias`.
        conflicting: String,
    },

    /// Symbol references a `base` currency/symbol not declared in the registry.
    #[error("symbol `{symbol}` references unknown base `{base}`")]
    UnknownBase {
        /// Symbol whose base is missing.
        symbol: String,
        /// Missing base symbol name.
        base: String,
    },

    /// Denomination graph contains a cycle among non-root `base` references.
    #[error("cyclic base currency chain detected: {}", chain.join(" -> "))]
    CyclicBase {
        /// Canonical symbol names forming the cycle (e.g. `["EUR", "CHF", "EUR"]`).
        chain: Vec<String>,
    },

    /// Two symbols belong to disconnected denomination roots and cannot be converted.
    #[error("cannot convert between `{from}` and `{to}`: disconnected base currencies")]
    DisconnectedBases {
        /// Source symbol or currency.
        from: String,
        /// Target symbol or currency.
        to: String,
    },

    /// Currency base chain exceeds maximum supported depth (currencies must reference a root base).
    #[error(
        "symbol `{symbol}` base currency `{base}` references non-root base `{base_of_base}`; multi-hop currency chains are not supported"
    )]
    ConversionChainTooDeep {
        /// Symbol whose base chain is too deep.
        symbol: String,
        /// Base currency of `symbol`.
        base: String,
        /// Non-root base of `base`.
        base_of_base: String,
    },

    /// Observations were not in strictly ascending chronological order.
    #[error(
        "series points must be strictly ascending by date (found {next_date} after {prev_date})"
    )]
    UnsortedSeries {
        /// Previous observation date.
        prev_date: NaiveDate,
        /// Out-of-order or duplicate observation date.
        next_date: NaiveDate,
    },

    /// Decimal value from cache could not be represented as a finite `f64`.
    #[error("decimal value {value} cannot be represented as a finite f64")]
    NonFiniteDecimal {
        /// Exact decimal that failed conversion.
        value: Decimal,
    },

    /// Applying a source scale factor overflowed to a non-finite float.
    #[error("scaling value {value} by {scale} on {date} produced a non-finite float")]
    ScaledValueOverflow {
        /// Calendar date of the observation.
        date: NaiveDate,
        /// Unscaled observation value.
        value: f64,
        /// Configured multiplicative scale.
        scale: f64,
    },

    /// Split factor is non-positive, non-finite, or produces a non-finite reciprocal.
    #[error("invalid split factor {value} on {date}: must be finite and > 0")]
    InvalidSplitFactor {
        /// Calendar date of the split.
        date: NaiveDate,
        /// Invalid split ratio.
        value: f64,
    },

    /// Corporate-action adjustment arithmetic overflowed to a non-finite float.
    #[error("adjustment arithmetic overflowed to a non-finite float on {date}")]
    AdjustmentOverflow {
        /// Calendar date where overflow occurred.
        date: NaiveDate,
    },

    /// Foreign-exchange leg rate is non-positive or non-finite.
    #[error("invalid FX rate {value} on {date}: must be finite and > 0")]
    InvalidFxRate {
        /// Calendar date of the FX observation.
        date: NaiveDate,
        /// Invalid exchange rate.
        value: f64,
    },

    /// Foreign-exchange conversion arithmetic overflowed to a non-finite float.
    #[error("FX conversion arithmetic overflowed to a non-finite float on {date}")]
    FxConversionOverflow {
        /// Calendar date where overflow occurred.
        date: NaiveDate,
    },

    /// Supplied date range has `start > end`.
    #[error("invalid date range: start {start} is after end {end}")]
    InvalidDateRange {
        /// Inclusive start date.
        start: NaiveDate,
        /// Inclusive end date.
        end: NaiveDate,
    },

    /// Date arithmetic overflowed when evaluating a relative time window or day offset.
    #[error("failed to evaluate date window relative to {reference}")]
    DateArithmeticOverflow {
        /// Reference date where arithmetic overflowed.
        reference: NaiveDate,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    #[googletest::test]
    fn format_series_errors_includes_actionable_context() -> Result<(), Box<dyn std::error::Error>>
    {
        let err = SeriesError::DuplicateAlias {
            alias: "APPLE".to_string(),
            existing: "AAPL".to_string(),
            conflicting: "AAPL2".to_string(),
        };
        assert_that!(err.to_string(), contains_substring("APPLE"));
        assert_that!(err.to_string(), contains_substring("AAPL"));

        let cycle = SeriesError::CyclicBase {
            chain: vec!["EUR".to_string(), "CHF".to_string(), "EUR".to_string()],
        };
        assert_that!(cycle.to_string(), contains_substring("EUR -> CHF -> EUR"));
        Ok(())
    }
}
