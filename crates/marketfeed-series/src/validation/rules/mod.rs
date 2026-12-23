pub(crate) mod config_hygiene;
pub(crate) mod coverage_gap;
pub(crate) mod cross_source;
pub(crate) mod currency;
pub(crate) mod dividend_vs_close;
pub(crate) mod event_frequency;
pub(crate) mod max_age;
pub(crate) mod price_cliff;
pub(crate) mod value_sanity;

pub use config_hygiene::{EmptySourcesDiagnostic, NonContributingFirstSourceDiagnostic};
pub use coverage_gap::CoverageGapExceededDiagnostic;
pub use cross_source::{CrossSourceDiscrepancyDiagnostic, CrossSourceMissingPointDiagnostic};
pub use currency::CurrencyMismatchDiagnostic;
pub use dividend_vs_close::DividendExceedsCloseDiagnostic;
pub use event_frequency::EventFrequencyOutOfBoundsDiagnostic;
pub use max_age::MaxAgeExceededDiagnostic;
pub use price_cliff::PriceCliffDiagnostic;
pub use value_sanity::{
    NegativeDividendDiagnostic, NonPositivePriceDiagnostic, NonPositiveSplitDiagnostic,
};
