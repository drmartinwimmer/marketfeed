# 0004. Lossless Cache Results, Generic Imports, and Server Seam

## Status

Accepted

## Context

`marketfeed-cache` sits between stateless provider clients (`marketfeed`) and higher-level time-series construction (`marketfeed-series`), while also needing to support two broader workflows:

1. **Efficient downstream time-series projection**: Higher layers frequently project cached observations onto a fixed-step continuous calendar timeline (e.g., daily slots distinguishing present values, confirmed non-trading days, and unfetched quota gaps). However, `marketfeed-cache` stores heterogeneous providers—including intraday snapshots (`CoinMarketCap`, `OpenExchangeRates` latest) and multi-asset/multi-exchange batches—where forcing a fixed daily step inside the cache crate would require lossy bucketing and symbol-selection rules.
2. **Pre-existing historical data & multi-machine sharing**: Users may need to ingest pre-existing historical datasets without coupling `marketfeed-cache` to external storage formats, and multiple machines may eventually share one cache archive, centralized provider API credentials, and globally coordinated throttling.

## Decision

Design the public API of `marketfeed-cache` around three clean boundaries:

- **Lossless, sorted `CacheResult<T>` envelope**:
  - Return a structured `CacheResult<T>` consisting of:
    - `records: Vec<CachedRecord<T>>` — lossless typed provider entries paired with per-record provenance (`fetched_at`, `origin`), preserving intraday snapshots, multi-asset records, and multi-exchange rows without bucketing.
    - `coverage: Vec<CoverageSpan>` — canonical, non-overlapping covered time spans annotated with freshness status so downstream layers know absent dates inside a covered span are confirmed empty rather than unfetched.
    - `gaps: Vec<CacheGap>` — canonical, non-overlapping uncovered spans annotated with explicit reasons (`QuotaExceeded { retry_after }`, `Offline`, `FetchFailed`).
  - Guarantee chronological ordering across `records`, `coverage`, and `gaps` so `marketfeed-series` can project them onto fixed-step continuous timelines in a single `O(N + steps)` linear pointer scan.
- **Generic, idempotent, provider-typed import APIs**:
  - Expose ingestion methods accepting `marketfeed` provider types (`MarketstackEodEntry`, `CoinmarketcapAssetQuote`, `OxrRates`, `XetraEntry`, `InvestingEntry`) with an explicit caller-supplied `recorded_at` timestamp, optional provenance label, and (for keyless CSV formats) an opaque `source_key`.
  - Tag imports with `origin = Import`, never charge them against API throttling quotas, and make re-importing identical `(natural_key, recorded_at, payload)` records idempotent.
- **Wire-ready types & backend-agnostic cache trait**:
  - Derive `Serialize` and `Deserialize` on all public query inputs, `CacheResult` types, policy configurations, and structured gap/staleness/error metadata.
  - Expose cache operations behind a backend-agnostic trait so `marketfeed-series` and `marketfeed-cli` depend on the abstraction rather than directly on `SqliteCache`—allowing a future `marketfeed-server` crate (and a corresponding remote HTTP cache client) to share a single SQLite archive, centralized credentials, and global single-flight throttling across multiple machines without changing callers or pulling distributed-database runtimes into `marketfeed-cache`.

## Consequences

- **Positive**: `marketfeed-cache` remains 100% lossless and provider-faithful while making fixed-step timeline projection in `marketfeed-series` simple and linear-time.
- **Positive**: External migration tools can populate `marketfeed-cache` cleanly using public provider types with zero coupling to external schemas.
- **Positive**: Multi-machine shared caching via `marketfeed-server` slots cleanly behind the cache trait without complicating local embedded SQLite usage or forcing async/network-DB dependencies on local users.
- **Trade-off**: Callers interact with a `CacheResult<T>` envelope rather than a bare `Vec<T>`, and the cache trait must remain disciplined and wire-friendly as new provider endpoints are added.
