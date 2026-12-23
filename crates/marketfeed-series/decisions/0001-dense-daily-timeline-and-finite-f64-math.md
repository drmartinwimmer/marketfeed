# 0001. Dense Fixed-Step Daily Timeline and Finite `f64` Analytical Math

## Status

Accepted

## Context

`marketfeed-series` sits directly above `marketfeed-cache` and is responsible for composing multi-source daily price histories, corporate action adjustments, FX conversions, and data-quality validation. Two foundational representation choices govern every algorithm in the crate:

1. **Timeline representation**: `marketfeed-cache` returns lossless, chronologically sorted `records` paired with canonical non-overlapping `coverage` and `gaps` spans so higher layers can distinguish confirmed non-trading days from unfetched ranges. Representing daily series as sparse `(date, value)` lists loses that distinction unless callers carry and re-intersect separate coverage intervals during every merge, FX join, and gap check.
2. **Numeric type**: `marketfeed` and `marketfeed-cache` store raw provider prices, dividends, splits, and exchange rates as exact `Decimal` values to guarantee lossless archival and audit fidelity. In `marketfeed-series`, however, almost every operation is multiplicative or divisive: FX inversions (`1 / rate`), cross-rates (`rate_b / rate_a`), split factors (`1 / split_ratio`), dividend adjustment factors (`(close - dividend) / close`), multi-decade cumulative adjustment products, source scaling, and relative discrepancy or cliff tolerances. Chained multiplications and divisions on fixed-width 96-bit `Decimal` values are prone to scale saturation, overflow, and rounding friction without improving analytical fidelity over IEEE-754 double precision.

## Decision

Model composed daily price series as a dense fixed-step calendar timeline and represent analytical series values as validated finite `f64`:

- **Dense fixed-step `DailySeries`**:
  - Store `start_date: NaiveDate` and a contiguous `slots: Vec<DaySlot>` where each index `i` represents `start_date + i days` and holds `DaySlot::Present(f64)`, `DaySlot::NoTrading`, or `DaySlot::Gap`.
  - Project each `CacheResult` onto `DailySeries` in a single `O(N + days)` linear pointer scan over its chronologically sorted `records`, `coverage`, and `gaps`: dates with a valid record become `Present(v)`, covered dates without a record become `NoTrading`, and uncovered dates become `Gap`.
  - Retain sparse chronological `EventSeries` (`Vec<(NaiveDate, f64)>`) for infrequent corporate-action tracks (`dividend`, `split`, and derived `adjustment` events) where dense daily storage would be >99% empty.
- **Finite `f64` analytical arithmetic (over `f32` and `Decimal`)**:
  - Convert `Decimal` observations from `marketfeed-cache` into `f64` at the series-projection boundary and reject any non-finite (`NaN`, `±∞`) result explicitly.
  - Prefer `f64` (~15–17 significant decimal digits) over `f32` (~7.2 significant decimal digits): upstream sources routinely exceed `f32` precision—CoinMarketCap quotes carry up to 15–17 significant digits, OpenExchangeRates alternative/crypto/high-nominal rates carry 8–12 digits, and high-priced equities or indices (e.g., six-figure share prices) lose cent accuracy in `f32`. Even for 5–6 digit inputs, multi-decade cumulative dividend/split adjustment chains and two-leg FX cross-rates accumulate noticeable drift in `f32` (`ε ≈ 1.2e-7`) while staying negligible in `f64` (`ε ≈ 2.2e-16`), and `serde_json` parses and represents JSON floats natively as `f64`.
  - Perform all scaling, FX inversion/conversion, adjustment-factor computation, and relative-tolerance comparisons in `f64`, adhering to workspace Clippy lints (`float_cmp`, `lossy_float_literal`) by comparing floats via explicit relative tolerances or total ordering rather than raw `==`.
  - Preserve 100% exact `Decimal` records untouched in `marketfeed` and `marketfeed-cache` for archival, audit, and exact accounting consumers.

## Consequences

- **Positive**: `O(1)` date indexing and lockstep linear scans make multi-source folding, exact-date FX conversion, and consecutive-gap detection trivial and fast.
- **Positive**: `NoTrading` vs. `Gap` distinction flows naturally through multi-source merging, FX conversion, and validation without separate interval bookkeeping.
- **Positive**: `f64` eliminates `Decimal` division/overflow edge cases across multi-decade cumulative adjustment chains and FX cross-rates while providing ~15–17 significant decimal digits and native JSON numeric ergonomics.
- **Trade-off**: Dense daily storage allocates one `DaySlot` per calendar day across a symbol's span (compact at ~16 bytes/day, ~58 KB per decade per symbol) and introduces standard IEEE-754 rounding on analytical series values (acceptable because lossless `Decimal` records remain preserved in `marketfeed-cache`).
