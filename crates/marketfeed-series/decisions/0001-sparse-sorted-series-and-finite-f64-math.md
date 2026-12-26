# 0001. Sparse Strictly-Sorted Series with Coverage Spans and Finite `f64` Analytical Math

## Status

Accepted (revised from dense slot storage to sparse observations + coverage spans)

## Context

`marketfeed-series` sits directly above `marketfeed-cache` and is responsible for composing multi-source daily price histories, corporate action adjustments, FX conversions, and data-quality validation. Two foundational representation choices govern every algorithm in the crate:

1. **Timeline representation**: `marketfeed-cache` returns lossless, chronologically sorted `records` paired with canonical non-overlapping `coverage` spans so higher layers can distinguish confirmed non-trading days from unfetched ranges. Storing a contiguous `DaySlot` per calendar day bloats memory and JSON output with ~115 `no_trading` weekend/holiday entries per year even though nearly every downstream operation (adjustments, cliffs, freshness, cross-source checks, resampling, and FX joins) iterates sparsely over present observations and cache coverage already arrives as a tiny list of disjoint `DateRange` spans.
2. **Numeric type**: `marketfeed` and `marketfeed-cache` store raw provider prices, dividends, splits, and exchange rates as exact `Decimal` values to guarantee lossless archival and audit fidelity. In `marketfeed-series`, however, almost every operation is multiplicative or divisive: FX inversions (`1 / rate`), cross-rates (`rate_b / rate_a`), split factors (`1 / split_ratio`), dividend adjustment factors (`(close - dividend) / close`), multi-decade cumulative adjustment products, source scaling, and relative discrepancy or cliff tolerances. Chained multiplications and divisions on fixed-width 96-bit `Decimal` values are prone to scale saturation, overflow, and rounding friction without improving analytical fidelity over IEEE-754 double precision.

## Decision

Unify all tracks around a sparse strictly-sorted `TimeSeries`, pair `DailySeries` with canonical disjoint coverage spans, and represent analytical series values as validated finite `f64`:

- **Sparse strictly-sorted `TimeSeries` + `DailySeries` coverage**:
  - Represent observations in `TimeSeries` as a private, strictly ascending, duplicate-free `Vec<SeriesPoint>` enforced by construction (`try_new`, streaming builders, `DedupByDateIter`, and `Deserialize`), used directly for `dividend`, `split`, and derived `adjustment` tracks.
  - Represent `DailySeries` as a `TimeSeries` paired with canonical sorted disjoint `coverage: Vec<DateRange>` spans. Any date resolves to `DaySlot::Present(v)` (in `points`), `DaySlot::NoTrading` (absent from `points` but inside `coverage`), or `DaySlot::Gap` (outside `coverage`) in `O(log N)` time, while `gaps()` runs in `O(spans)` time and an on-demand `dense_iter(range)` remains available when a caller wants contiguous day-by-day slots.
- **Finite `f64` analytical arithmetic (over `f32` and `Decimal`)**:
  - Convert `Decimal` observations from `marketfeed-cache` into `f64` at the series-projection boundary and reject any non-finite (`NaN`, `±∞`) result explicitly.
  - Prefer `f64` (~15–17 significant decimal digits) over `f32` (~7.2 significant decimal digits): upstream sources routinely exceed `f32` precision—CoinMarketCap quotes carry up to 15–17 significant digits, OpenExchangeRates alternative/crypto/high-nominal rates carry 8–12 digits, and high-priced equities or indices lose cent accuracy in `f32`. Even for 5–6 digit inputs, multi-decade cumulative dividend/split adjustment chains and two-leg FX cross-rates accumulate noticeable drift in `f32` (`ε ≈ 1.2e-7`) while staying negligible in `f64` (`ε ≈ 2.2e-16`), and `serde_json` parses and represents JSON floats natively as `f64`.
  - Perform all scaling, FX inversion/conversion, adjustment-factor computation, and relative-tolerance comparisons in `f64`, adhering to workspace Clippy lints (`float_cmp`, `lossy_float_literal`) by comparing floats via explicit relative tolerances or total ordering rather than raw `==`.
  - Preserve 100% exact `Decimal` records untouched in `marketfeed` and `marketfeed-cache` for archival, audit, and exact accounting consumers.

## Consequences

- **Positive**: One unified sparse observation model across all four tracks eliminates dense slot materialization, shrinks JSON output and RAM usage, makes `point_near` `O(log N)` and `gaps()` `O(spans)`, and preserves full `Present | NoTrading | Gap` semantics through merging and FX conversion.
- **Positive**: Enforcing strictly ascending unique dates by construction prevents ordering regressions across `binary_search`, `PointZip`, adjustments, and validation rules.
- **Positive**: `f64` eliminates `Decimal` division/overflow edge cases across multi-decade cumulative adjustment chains and FX cross-rates while providing ~15–17 significant decimal digits and native JSON numeric ergonomics.
- **Trade-off**: Random date lookup on `DailySeries` is `O(log N)` rather than `O(1)` array indexing (negligible at ~11 comparisons per decade), and analytical values incur standard IEEE-754 rounding (acceptable because lossless `Decimal` records remain preserved in `marketfeed-cache`).
