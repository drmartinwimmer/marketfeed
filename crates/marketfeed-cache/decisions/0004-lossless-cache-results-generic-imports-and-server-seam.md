# 0004. Lossless Cache Results, Generic Imports, and Server Seam

## Status

Accepted

## Context

`marketfeed-cache` sits between stateless provider clients (`marketfeed`) and higher-level time-series construction (`marketfeed-series`), while also supporting two broader workflows:

1. **Efficient downstream time-series projection**: Higher layers frequently project cached observations onto a fixed-step continuous calendar timeline (e.g., daily slots distinguishing present values, confirmed non-trading days, and uncovered gaps). However, `marketfeed-cache` stores heterogeneous providers—including intraday snapshots (`CoinMarketCap`, `OpenExchangeRates` latest) and multi-asset/multi-exchange records—where forcing a fixed daily step inside the cache crate would require lossy bucketing rules.
2. **Pre-existing historical data & multi-machine sharing**: Users may need to ingest pre-existing historical datasets without coupling `marketfeed-cache` to external storage formats, and multiple machines may eventually share one cache archive, centralized provider API credentials, and globally coordinated throttling.

## Decision

Design the public API of `marketfeed-cache` around three clean boundaries:

- **Lossless, sorted `CacheResult<T>` envelope**:
  - Return a structured `CacheResult<T>` from read-only queries consisting of:
    - `records: Vec<CachedRecord<T>>` — lossless typed provider entries paired with per-record provenance (`fetched_at`, `origin`), preserving intraday snapshots, multi-asset records, and multi-exchange rows without bucketing.
    - `coverage: Vec<CoverageSpan>` — canonical, non-overlapping covered time spans annotated with freshness status so downstream layers know absent dates inside a covered span are confirmed empty rather than unfetched.
    - `gaps: Vec<CacheGap>` — canonical, non-overlapping uncovered spans within the requested range.
  - Guarantee chronological ordering across `records`, `coverage`, and `gaps` so `marketfeed-series` can project them onto fixed-step continuous timelines in a single `O(N + steps)` linear pointer scan.
- **Generic, idempotent, provider-typed import APIs**:
  - Expose ingestion methods accepting `marketfeed` provider types (`MarketstackEodEntry`, `CoinmarketcapAssetQuote`, `OxrRates`, `XetraEntry`, `InvestingEntry`) with an explicit caller-supplied `recorded_at` timestamp, optional provenance label, and (for keyless CSV formats) an opaque `source_key`.
  - Tag imports with `origin = Import`, never charge them against API throttling quotas, and make re-importing identical `(natural_key, recorded_at, payload)` records idempotent.
- **Wire-ready types & concise read trait**:
  - Derive `Serialize` and `Deserialize` on all public result envelopes, update reports, strongly typed fetch request metadata, and configuration types.
  - Expose the five read-only provider query methods behind a concise `MarketfeedCache` trait so `marketfeed-series` and `marketfeed-cli` can depend on local `SqliteCache` or a future HTTP client targeting `marketfeed-server` without trait-object indirection or coupling to SQLite internals.

## Consequences

- **Positive**: `marketfeed-cache` remains 100% lossless and provider-faithful while making fixed-step timeline projection in `marketfeed-series` simple and linear-time.
- **Positive**: External migration tools can populate `marketfeed-cache` cleanly using public provider types with zero coupling to external schemas.
- **Positive**: Multi-machine shared caching via `marketfeed-server` slots cleanly behind wire-serializable models and the concise read trait without complicating local embedded SQLite usage.
- **Trade-off**: Callers inspect `CacheResult<T>` rather than a bare `Vec<T>`, and live updates happen via explicit update calls rather than implicitly inside reads.
