# 0002. Separated Cache Updates, Read-Only Queries, and Provider Fetch Strategies

## Status

Accepted

## Context

Combining live upstream fetching, multi-symbol quota batching, throttling fallbacks, and bitemporal reads inside a single query API couples two fundamentally different operations:

1. **Reading market data** is typically per-symbol, side-effect-free, and needs to work offline or against an `as-of` timestamp without requiring API clients or retry policies.
2. **Updating the cache** benefits from explicit multi-symbol batching (Marketstack and CoinMarketCap bill per call/page regardless of symbol count), unfiltered full-sheet OXR fetches, and explicit quota-reserve control over historical backfills.

Meanwhile, `marketfeed` intentionally encapsulates provider-specific pagination behind `PageLimit` rather than exposing raw offset/page mechanics to downstream crates.

## Decision

Strictly separate read-only cache queries from explicit per-provider cache update operations, while keeping `marketfeed`'s pagination abstraction intact:

- **Read-only queries**:
  - Expose direct per-provider read methods taking minimal parameters (`symbol`/`base`/`source_key`, optional range, optional `as_of`) that read strictly from SQLite and never invoke upstream HTTP clients.
  - Default reads merge the latest stored version per natural key across fetches (covering gaps across historical fetches); `as_of` reads restrict to `first_fetched_at <= as_of`.
- **Explicit provider-aware update methods**:
  - Accept upstream client references directly (no stored trait objects on the cache) plus explicit `RefreshMode` (`IfStale` or `Force`) and timestamp `now`.
  - **Marketstack EOD**:
    - `update_marketstack_recent` batches stale symbols into one `PageLimit::Pages(1)` (`SortOrder::Desc`) call, capturing recent overlap at 1 request credit and recording negative coverage for empty responses.
    - `update_marketstack_history` performs bounded range backfill or full-history reload (`PageLimit::All`, `SortOrder::Desc`) for a symbol, guarded by a configurable quota reserve (`min_remaining_quota`) so low-priority historical reloads never starve recent updates.
    - Uses `MarketstackClient::eod_with_stats` so `marketfeed` preserves opaque pagination while reporting exact `requests_sent` for quota accounting.
  - **OpenExchangeRates**:
    - `update_oxr_latest` fetches the unfiltered full currency sheet (including alternative currencies) when stale.
    - `update_oxr_historical` fetches uncovered closed past dates in a requested `DateRange` (unfiltered full sheet including alternative currencies), skipping permanently covered past dates and stopping cleanly if throttled.
  - **CoinMarketCap**:
    - `update_coinmarketcap` batches stale symbols into one `quotes_latest` call, records actual `status.credit_count` as cost, and accumulates timestamped snapshots losslessly.

## Consequences

- **Positive**: Read APIs are minimal, pure, offline-safe, and free of query-policy objects or upstream client coupling.
- **Positive**: Multi-symbol batching and historical quota reserves are explicit, predictable, and easy to reason about.
- **Positive**: `marketfeed`'s transparent pagination abstraction remains unbroken while still giving `marketfeed-cache` exact request-count accounting.
- **Trade-off**: Callers that want fresh data explicitly invoke an update step before reading rather than triggering network I/O transparently inside read calls.
