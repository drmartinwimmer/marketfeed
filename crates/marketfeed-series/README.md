# marketfeed-series

[![CI](https://github.com/drmartinwimmer/marketfeed/actions/workflows/ci.yml/badge.svg)](https://github.com/drmartinwimmer/marketfeed/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/marketfeed-series.svg)](https://crates.io/crates/marketfeed-series)
[![Docs.rs](https://docs.rs/marketfeed-series/badge.svg)](https://docs.rs/marketfeed-series)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://opensource.org/licenses/MIT)
[![MSRV: 1.89+](https://img.shields.io/badge/MSRV-1.89%2B-blue.svg?logo=rust)](https://www.rust-lang.org/)

Normalized time-series construction, corporate-action adjustments, foreign-exchange conversion, declarative data-quality workarounds, and pure validation for [`marketfeed`](../marketfeed).

## Overview

`marketfeed-series` constructs on-demand multi-track time series purely in memory from any [`MarketfeedCache`](../marketfeed-cache) backend and declarative JSON configuration:

- **Sparse Strictly-Sorted Time Series with Explicit Coverage & Finite `f64` Math**: Builds compact, strictly ascending `TimeSeries` observations guaranteed sorted by construction, paired on the `day` track with canonical disjoint cache coverage spans (`DailySeries`) to distinguish `Present(f64)`, `NoTrading`, and `Gap` without storing weekend/holiday slots.
- **Multi-Track Composition & Three Adjustment Modes**: Builds `day`, `dividend`, `split`, and derived `adjustment` tracks per symbol, supporting `Raw`, `SplitAdjusted`, and `TotalReturn` (splits + dividends) views.
- **Declarative JSON Workarounds**: Combines priority-ordered heterogeneous sources (`Marketstack`, `CoinMarketCap`, `OpenExchangeRates`, `Xetra`, `Investing.com`, and inline `manual` entries) with first-wins precedence, date windows, scaling factors, exclusions, pre-split-adjusted normalization, separate `validate_sources`, and structured `note`/`reason` metadata.
- **Strict Exact-Date FX Conversion & Point Lookups**: Converts series strictly by exact calendar date across the symbol denomination graph while offering explicit nearest-date helpers (`price_near`, `exchange_rate_near`) for single-date valuation.
- **Pure Validation & Read-Only Sync Planning**: Emits wire-serializable `ValidationReport` diagnostics without side effects and derives deduplicated `CacheUpdatePlan` targets for explicit cache updates.

See [`SPEC.md`](./SPEC.md) and [`decisions/`](./decisions/) for full architectural details.

## License

MIT
