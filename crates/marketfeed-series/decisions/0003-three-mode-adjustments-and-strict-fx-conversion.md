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
- **Single-hop currency denomination graph**:
  - Represent currencies as symbols within the same registry, where a root currency sets `base == symbol` (e.g., `USD` -> `USD`) and non-root currencies reference a root currency directly, priced as 1 unit of currency in `base` (inverting OpenExchangeRates `1 / rate`, with cross-rate calculation when the OXR sheet base differs from the configured `base`).
  - Support identity conversion (`from == to`), single-leg conversion to/from the root base (`Multiply` / `Divide`), and two-leg cross-conversion (`Cross`) between any two currencies sharing a root base using a zero-allocation `Copy` conversion plan; reject disconnected, cyclic, or multi-hop currency chains with typed errors at config validation time.
- **Strict exact-date FX conversion on series + explicit nearest-date point lookups**:
  - Converting a `DailySeries` aligns observations strictly by exact calendar date via `PointZip`: a converted observation is emitted only when the instrument price and all required FX rate observations exist on that exact date, and canonical coverage spans are intersected so `Gap` propagates over `NoTrading`.
  - Provide dedicated single-date point helpers (`price_near`, `exchange_rate_near`) that explicitly resolve the nearest earlier observation (or earliest available if before series start) in `O(log N)` time and return the actual observation date alongside the value so callers opt into carry-forward deliberately when valuing a single date.

## Consequences

- **Positive**: Callers choose the exact analytical lens (`Raw`, `SplitAdjusted`, `TotalReturn`) without recomposing underlying sources or risking double-adjustment.
- **Positive**: Single-hop currency graphs keep `ConversionPath` a zero-allocation `Copy` enum while covering identity, direct, and cross-currency conversions.
- **Positive**: Strict exact-date FX conversion prevents silent masking of FX cache gaps and preserves `Present | NoTrading | Gap` semantics through coverage intersection.
- **Trade-off**: Multi-hop currency chains (depth ≥ 2 among currencies themselves) are disallowed, and callers consuming a converted `DailySeries` across mismatched holiday calendars will see `NoTrading` on dates lacking an exact-day FX observation and must decide explicitly whether to carry forward in downstream analytics.
