use crate::series::SeriesTrack;
use crate::validation::rules::{
    CoverageGapExceededDiagnostic, CrossSourceDiscrepancyDiagnostic,
    CrossSourceMissingPointDiagnostic, CurrencyMismatchDiagnostic, DividendExceedsCloseDiagnostic,
    EmptySourcesDiagnostic, EventFrequencyOutOfBoundsDiagnostic, MaxAgeExceededDiagnostic,
    NegativeDividendDiagnostic, NonContributingFirstSourceDiagnostic, NonPositivePriceDiagnostic,
    NonPositiveSplitDiagnostic, PriceCliffDiagnostic,
};
use chrono::NaiveDate;
use marketfeed_cache::DateRange;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use strum::{AsRefStr, Display, EnumString};

/// Severity level assigned to a validation [`Diagnostic`].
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
pub enum DiagnosticSeverity {
    /// Informational finding.
    Info,
    /// Actionable data-quality warning (freshness lag, coverage gap, cliff, discrepancy).
    Warning,
    /// Hard integrity error (non-positive price/split, dividend >= close, currency mismatch).
    Error,
}

/// Stable machine-readable diagnostic code identifying the class of validation finding.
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
pub enum DiagnosticCode {
    /// Track declares zero active (non-`skip`) sources.
    EmptySources,
    /// First active source uses `validate` mode, so no base values are populated before validating.
    NonContributingFirstSource,
    /// Non-positive daily price encountered (`<= 0`).
    NonPositivePrice,
    /// Non-positive split ratio encountered (`<= 0`).
    NonPositiveSplit,
    /// Negative dividend amount encountered (`< 0`).
    NegativeDividend,
    /// Dividend on a date is greater than or equal to the unadjusted close price.
    DividendExceedsClose,
    /// Latest observation in the track is older than configured `max_age`.
    MaxAgeExceeded,
    /// Consecutive uncovered `Gap` run exceeds configured `max_gap_days`.
    CoverageGapExceeded,
    /// Split-adjusted single-day relative price move exceeds configured threshold.
    PriceCliff,
    /// Secondary source value diverges from composed value beyond tolerance.
    CrossSourceDiscrepancy,
    /// A `validate` source contains a point missing from the composed track.
    CrossSourceMissingPoint,
    /// Event count in trailing window falls outside configured min/max bounds.
    EventFrequencyOutOfBounds,
    /// Upstream provider `price_currency` metadata disagrees with the symbol's configured `base`.
    CurrencyMismatch,
}

/// Structured, `thiserror`-formatted validation finding owned by each validation rule.
#[derive(Debug, Clone, PartialEq, thiserror::Error, Deserialize, Serialize)]
#[serde(tag = "code", content = "details", rename_all = "snake_case")]
pub enum RuleDiagnostic {
    /// Track declares zero active sources.
    #[error(transparent)]
    EmptySources(#[from] EmptySourcesDiagnostic),
    /// First active source uses `validate` mode.
    #[error(transparent)]
    NonContributingFirstSource(#[from] NonContributingFirstSourceDiagnostic),
    /// Non-positive close price encountered.
    #[error(transparent)]
    NonPositivePrice(#[from] NonPositivePriceDiagnostic),
    /// Non-positive split factor encountered.
    #[error(transparent)]
    NonPositiveSplit(#[from] NonPositiveSplitDiagnostic),
    /// Negative dividend encountered.
    #[error(transparent)]
    NegativeDividend(#[from] NegativeDividendDiagnostic),
    /// Dividend is greater than or equal to the unadjusted close price.
    #[error(transparent)]
    DividendExceedsClose(#[from] DividendExceedsCloseDiagnostic),
    /// Latest observation exceeds configured `max_age`.
    #[error(transparent)]
    MaxAgeExceeded(#[from] MaxAgeExceededDiagnostic),
    /// Consecutive uncovered gap run exceeds `max_gap_days`.
    #[error(transparent)]
    CoverageGapExceeded(#[from] CoverageGapExceededDiagnostic),
    /// Split-adjusted daily price move exceeds threshold.
    #[error(transparent)]
    PriceCliff(#[from] PriceCliffDiagnostic),
    /// Secondary source diverges from composed value beyond tolerance.
    #[error(transparent)]
    CrossSourceDiscrepancy(#[from] CrossSourceDiscrepancyDiagnostic),
    /// Validation source contains a point missing from the composed track.
    #[error(transparent)]
    CrossSourceMissingPoint(#[from] CrossSourceMissingPointDiagnostic),
    /// Event count within trailing window falls outside configured bounds.
    #[error(transparent)]
    EventFrequencyOutOfBounds(#[from] EventFrequencyOutOfBoundsDiagnostic),
    /// Upstream `price_currency` disagrees with configured symbol `base`.
    #[error(transparent)]
    CurrencyMismatch(#[from] CurrencyMismatchDiagnostic),
}

impl RuleDiagnostic {
    /// Returns the inherent [`DiagnosticSeverity`] for this finding.
    #[must_use]
    pub const fn severity(&self) -> DiagnosticSeverity {
        match self {
            Self::NonPositivePrice(_)
            | Self::NonPositiveSplit(_)
            | Self::NegativeDividend(_)
            | Self::DividendExceedsClose(_)
            | Self::CurrencyMismatch(_) => DiagnosticSeverity::Error,
            Self::EmptySources(_)
            | Self::NonContributingFirstSource(_)
            | Self::MaxAgeExceeded(_)
            | Self::CoverageGapExceeded(_)
            | Self::PriceCliff(_)
            | Self::CrossSourceDiscrepancy(_)
            | Self::CrossSourceMissingPoint(_)
            | Self::EventFrequencyOutOfBounds(_) => DiagnosticSeverity::Warning,
        }
    }

    /// Returns the stable machine-readable [`DiagnosticCode`] for this finding.
    #[must_use]
    pub const fn code(&self) -> DiagnosticCode {
        match self {
            Self::EmptySources(_) => DiagnosticCode::EmptySources,
            Self::NonContributingFirstSource(_) => DiagnosticCode::NonContributingFirstSource,
            Self::NonPositivePrice(_) => DiagnosticCode::NonPositivePrice,
            Self::NonPositiveSplit(_) => DiagnosticCode::NonPositiveSplit,
            Self::NegativeDividend(_) => DiagnosticCode::NegativeDividend,
            Self::DividendExceedsClose(_) => DiagnosticCode::DividendExceedsClose,
            Self::MaxAgeExceeded(_) => DiagnosticCode::MaxAgeExceeded,
            Self::CoverageGapExceeded(_) => DiagnosticCode::CoverageGapExceeded,
            Self::PriceCliff(_) => DiagnosticCode::PriceCliff,
            Self::CrossSourceDiscrepancy(_) => DiagnosticCode::CrossSourceDiscrepancy,
            Self::CrossSourceMissingPoint(_) => DiagnosticCode::CrossSourceMissingPoint,
            Self::EventFrequencyOutOfBounds(_) => DiagnosticCode::EventFrequencyOutOfBounds,
            Self::CurrencyMismatch(_) => DiagnosticCode::CurrencyMismatch,
        }
    }

    /// Returns the single calendar date associated with this finding, if applicable.
    #[must_use]
    pub const fn date(&self) -> Option<NaiveDate> {
        match self {
            Self::NonPositivePrice(d) => Some(d.date),
            Self::NonPositiveSplit(d) => Some(d.date),
            Self::NegativeDividend(d) => Some(d.date),
            Self::DividendExceedsClose(d) => Some(d.date),
            Self::MaxAgeExceeded(d) => Some(d.latest_date),
            Self::PriceCliff(d) => Some(d.date),
            Self::CrossSourceDiscrepancy(d) => Some(d.date),
            Self::CrossSourceMissingPoint(d) => Some(d.date),
            Self::CurrencyMismatch(d) => Some(d.date),
            Self::EmptySources(_)
            | Self::NonContributingFirstSource(_)
            | Self::CoverageGapExceeded(_)
            | Self::EventFrequencyOutOfBounds(_) => None,
        }
    }

    /// Returns the inclusive date range associated with this finding, if applicable.
    #[must_use]
    pub const fn date_range(&self) -> Option<DateRange> {
        match self {
            Self::CoverageGapExceeded(d) => Some(d.range),
            Self::EventFrequencyOutOfBounds(d) => Some(d.range),
            Self::EmptySources(_)
            | Self::NonContributingFirstSource(_)
            | Self::NonPositivePrice(_)
            | Self::NonPositiveSplit(_)
            | Self::NegativeDividend(_)
            | Self::DividendExceedsClose(_)
            | Self::MaxAgeExceeded(_)
            | Self::PriceCliff(_)
            | Self::CrossSourceDiscrepancy(_)
            | Self::CrossSourceMissingPoint(_)
            | Self::CurrencyMismatch(_) => None,
        }
    }
}

/// Single structured, wire-serializable validation finding attached to a symbol and track.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{symbol} ({track}): {kind}")]
pub struct ValidationDiagnostic {
    /// Canonical symbol name.
    pub symbol: String,
    /// Track where the finding occurred.
    pub track: SeriesTrack,
    /// Typed rule finding carrying structured metadata and `thiserror` formatting.
    pub kind: RuleDiagnostic,
}

impl ValidationDiagnostic {
    /// Creates a new [`ValidationDiagnostic`] for `(symbol, track)` from any rule diagnostic type.
    #[must_use]
    pub fn new(
        symbol: impl Into<String>,
        track: SeriesTrack,
        kind: impl Into<RuleDiagnostic>,
    ) -> Self {
        Self {
            symbol: symbol.into(),
            track,
            kind: kind.into(),
        }
    }

    /// Returns the inherent [`DiagnosticSeverity`] of this diagnostic.
    #[must_use]
    pub const fn severity(&self) -> DiagnosticSeverity {
        self.kind.severity()
    }

    /// Returns the machine-readable [`DiagnosticCode`] of this diagnostic.
    #[must_use]
    pub const fn code(&self) -> DiagnosticCode {
        self.kind.code()
    }

    /// Returns the single calendar date associated with this diagnostic, if any.
    #[must_use]
    pub const fn date(&self) -> Option<NaiveDate> {
        self.kind.date()
    }

    /// Returns the inclusive date range associated with this diagnostic, if any.
    #[must_use]
    pub const fn date_range(&self) -> Option<DateRange> {
        self.kind.date_range()
    }
}

#[derive(Serialize)]
struct DiagnosticWireRef<'a> {
    severity: DiagnosticSeverity,
    symbol: &'a str,
    track: SeriesTrack,
    message: String,
    kind: &'a RuleDiagnostic,
}

#[derive(Deserialize)]
struct DiagnosticWireOwned {
    symbol: String,
    track: SeriesTrack,
    kind: RuleDiagnostic,
}

impl Serialize for ValidationDiagnostic {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let wire = DiagnosticWireRef {
            severity: self.severity(),
            symbol: &self.symbol,
            track: self.track,
            message: self.kind.to_string(),
            kind: &self.kind,
        };
        wire.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ValidationDiagnostic {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = DiagnosticWireOwned::deserialize(deserializer)?;
        Ok(Self {
            symbol: wire.symbol,
            track: wire.track,
            kind: wire.kind,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    #[googletest::test]
    fn roundtrip_diagnostic_json_preserves_kind_severity_and_message()
    -> Result<(), Box<dyn std::error::Error>> {
        let date = NaiveDate::from_ymd_opt(2025, 1, 2).ok_or("date")?;
        let prev_date = NaiveDate::from_ymd_opt(2025, 1, 1).ok_or("prev_date")?;
        let diag = ValidationDiagnostic::new(
            "AAPL",
            SeriesTrack::Day,
            PriceCliffDiagnostic {
                date,
                previous_date: prev_date,
                previous_price: 100.0,
                current_price: 25.0,
                change_ratio: 0.75,
                threshold: 0.5,
            },
        );

        assert_that!(diag.severity(), eq(DiagnosticSeverity::Warning));
        assert_that!(diag.code(), eq(DiagnosticCode::PriceCliff));
        assert_that!(diag.date(), some(eq(date)));
        assert_that!(diag.to_string(), contains_substring("75.00%"));

        let encoded = serde_json::to_string(&diag)?;
        let value: serde_json::Value = serde_json::from_str(&encoded)?;
        assert_that!(
            value.get("severity").and_then(serde_json::Value::as_str),
            some(eq("warning"))
        );
        assert_that!(
            value.get("message").and_then(serde_json::Value::as_str),
            some(contains_substring("75.00%"))
        );

        let decoded: ValidationDiagnostic = serde_json::from_str(&encoded)?;
        assert_that!(&decoded, eq(&diag));
        Ok(())
    }
}
