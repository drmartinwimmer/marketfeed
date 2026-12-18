# marketfeed-cache

[![CI](https://github.com/drmartinwimmer/marketfeed/actions/workflows/ci.yml/badge.svg)](https://github.com/drmartinwimmer/marketfeed/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/marketfeed-cache.svg)](https://crates.io/crates/marketfeed-cache)
[![Docs.rs](https://docs.rs/marketfeed-cache/badge.svg)](https://docs.rs/marketfeed-cache)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://opensource.org/licenses/MIT)
[![MSRV: 1.89+](https://img.shields.io/badge/MSRV-1.89%2B-blue.svg?logo=rust)](https://www.rust-lang.org/)

SQLite-backed cache, persistent quota throttler, and bitemporal historical archive for [`marketfeed`](../marketfeed).

## Overview

`marketfeed-cache` separates **read-only local queries** from **explicit provider updates** on top of the stateless `marketfeed` client crate:

- **Unified SQLite Archive**: Stores complete, lossless typed payloads for online REST providers (`Marketstack`, `CoinMarketCap`, `OpenExchangeRates`) and offline CSV imports (`Xetra`, `Investing.com`) in a single WAL-mode SQLite database with forward-only `PRAGMA user_version` migrations.
- **Bitemporal & Audit Fidelity**: Deduplicates unchanged observations while tracking `first_fetched_at`, `last_confirmed_at`, strongly typed fetch metadata, and immutable fetch membership links—supporting default gap-filling latest views, exact `as-of` point-in-time reconstruction, and audit inspection.
- **Separated Reads & Quota-Safe Updates**: Cache reads never perform network I/O and return chronologically sorted `records`, `coverage`, and uncovered `gaps`. Explicit per-provider `update_*` methods handle multi-symbol batching, unfiltered OXR sheets, persistent multi-window throttling, duration/cron freshness schedules, and non-blocking failure backoff.
- **Generic Imports & Server Seam**: Provides idempotent zero-quota provider-typed import APIs and exposes wire-serializable types behind a concise `MarketfeedCache` read trait.

See [`SPEC.md`](./SPEC.md) and [`decisions/`](./decisions/) for full architectural details.

## License

MIT
