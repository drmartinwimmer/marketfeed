# 0003. Three-Mode Price Adjustments and Strict Exact-Date FX Conversion

## Status

Accepted

## Context

Downstream consumers query daily price histories for distinct analytical purposes:

1. **Unadjusted (`Raw`) prices** are needed for verifying historical execution prices, reconciling brokerage statements, and inspecting raw exchange quotes.
2. **Split-adjusted (`SplitAdjusted`) prices** are needed for price-only charting, comparing against split-adjusted external feeds, and detecting unrecorded splits or price anomalies without dividend-reinvestment drift.
3. **Total-return (`TotalReturn`) prices** (incorporating both splits and reinvested cash dividends) are needed for accurate long-term return and performance comparisons across dividend-paying and accumulating instruments.

In addition, instruments are quoted in different currencies and frequently need conversion into a target reporting currency. When converting a daily time series across currencies, a subtle ambiguity arises if an instrument trades on a calendar day where an FX rate is absent (for example, due to a market holiday or a cache gap): silently carrying forward an older FX rate masks missing FX coverage and can fabricate subtle valuation jumps.

## Decision

Model corporate-action adjustments and FX conversion with explicit, unambiguous semantics:

- **Three explicit `AdjustmentMode` variants**:
  - `Raw`: Return unadjusted daily close prices directly from the `day` track.
  - `SplitAdjusted`: Derive backward-cumulative factors from the `split` track (`1.0 / split_ratio` per split event) and multiply every date strictly prior to each split date, anchoring post-event dates at `1.0`.
  - `TotalReturn`: Combine `split` factors (`1.0 / split_ratio`) and `dividend` factors (`(close - dividend) / close`, computed against the unadjusted close on the dividend date) multiplicatively on matching dates and propagate backward across all strictly prior dates, anchoring at `1.0` after the latest event.
- **Unified symbol-and-base currency graph**:
  - Represent currencies as symbols within the same registry, where a root currency sets `base == symbol` (e.g., `USD` -> `USD`) and other currencies are priced as 1 unit of currency in `base` (inverting OpenExchangeRates `1 / rate`, with cross-rate calculation when the OXR sheet base differs from the configured `base`).
  - Support identity conversion (`from == to`), single-leg conversion to/from the root base, and two-leg conversion between any two symbols sharing a root base; reject disconnected or cyclic base graphs with a typed error.
- **Strict exact-date FX conversion on series + explicit nearest-date point lookups**:
  - Converting a `DailySeries` aligns `day` slots strictly by exact calendar date: a converted slot is `Present(v)` only when the instrument price and all required FX rate slots are `Present` on that exact date. Missing FX slots never silently carry forward on a series—`Gap` takes precedence over `NoTrading` in the converted slot so missing FX data stays visible.
  - Provide dedicated single-date point helpers (`price_near`, `exchange_rate_near`) that explicitly resolve the nearest earlier `Present` observation (or earliest available if before series start) and return the actual observation date alongside the value so callers opt into carry-forward deliberately when valuing a single date.

## Consequences

- **Positive**: Callers choose the exact analytical lens (`Raw`, `SplitAdjusted`, `TotalReturn`) without recomposing underlying sources or risking double-adjustment.
- **Positive**: Strict exact-date FX conversion prevents silent masking of FX cache gaps and aligns cleanly with the dense `Present | NoTrading | Gap` timeline model.
- **Positive**: Explicit `price_near` and `exchange_rate_near` helpers still serve single-date valuation ergonomics while surfacing the exact date used.
- **Trade-off**: Callers consuming a converted `DailySeries` across mismatched holiday calendars will observe `NoTrading` slots on dates lacking an exact-day FX observation and must decide explicitly whether to carry forward in downstream analytics.
