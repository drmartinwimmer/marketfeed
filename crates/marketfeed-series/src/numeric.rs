use crate::error::SeriesError;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

/// Extension methods for converting exact [`Decimal`] values to validated finite `f64`.
pub(crate) trait DecimalExt {
    /// Converts `self` into a finite `f64`.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::NonFiniteDecimal`] if conversion fails or yields a non-finite float.
    fn to_finite_f64(self) -> Result<f64, SeriesError>;
}

impl DecimalExt for Decimal {
    fn to_finite_f64(self) -> Result<f64, SeriesError> {
        let converted = self
            .to_f64()
            .ok_or(SeriesError::NonFiniteDecimal { value: self })?;
        if !converted.is_finite() {
            return Err(SeriesError::NonFiniteDecimal { value: self });
        }
        Ok(converted)
    }
}

/// Extension methods for validated finite `f64` arithmetic and tolerant comparisons.
pub(crate) trait FloatExt {
    /// Returns `Ok(self)` if `self` is finite, otherwise invokes `on_non_finite` to build an error.
    ///
    /// # Errors
    ///
    /// Returns the error produced by `on_non_finite` when `self` is `NaN` or `±∞`.
    fn require_finite(
        self,
        on_non_finite: impl FnOnce() -> SeriesError,
    ) -> Result<f64, SeriesError>;

    /// Computes relative difference `|self - other| / max(|self|, |other|, f64::MIN_POSITIVE)` for
    /// discrepancy checks without raw floating-point equality.
    fn relative_diff(self, other: f64) -> f64;

    /// Returns `true` if `self` and `other` are within relative `tolerance` (falling back to
    /// exact bit equality via `total_cmp` when `tolerance <= 0.0`).
    fn approx_eq(self, other: f64, tolerance: f64) -> bool;
}

impl FloatExt for f64 {
    fn require_finite(
        self,
        on_non_finite: impl FnOnce() -> SeriesError,
    ) -> Result<f64, SeriesError> {
        if self.is_finite() {
            Ok(self)
        } else {
            Err(on_non_finite())
        }
    }

    fn relative_diff(self, other: f64) -> f64 {
        let denom = self.abs().max(other.abs());
        if denom <= Self::MIN_POSITIVE {
            (self - other).abs()
        } else {
            (self - other).abs() / denom
        }
    }

    fn approx_eq(self, other: f64, tolerance: f64) -> bool {
        if tolerance <= 0.0 {
            self.total_cmp(&other).is_eq()
        } else {
            self.relative_diff(other) <= tolerance
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use googletest::prelude::*;

    #[googletest::test]
    fn require_finite_rejects_nan_and_infinity() -> Result<(), Box<dyn std::error::Error>> {
        let date = NaiveDate::from_ymd_opt(2025, 1, 1).ok_or("invalid date")?;
        assert_that!(
            f64::NAN.require_finite(|| SeriesError::AdjustmentOverflow { date }),
            err(pat!(SeriesError::AdjustmentOverflow { .. }))
        );
        assert_that!(
            f64::INFINITY.require_finite(|| SeriesError::FxConversionOverflow { date }),
            err(pat!(SeriesError::FxConversionOverflow { .. }))
        );
        assert_that!(
            42.5_f64.require_finite(|| SeriesError::AdjustmentOverflow { date })?,
            eq(42.5)
        );
        assert_that!(Decimal::new(12345, 2).to_finite_f64()?, eq(123.45));
        Ok(())
    }
}
