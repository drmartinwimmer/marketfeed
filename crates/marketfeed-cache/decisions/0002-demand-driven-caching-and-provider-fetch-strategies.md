# 0002. Demand-Driven Caching and Provider-Aware Fetch Strategies

## Status

Accepted

## Context

Financial market data APIs exhibit distinct pricing, pagination, and mutability characteristics that make naive HTTP request-key caching inefficient:

- **Marketstack `/v2/eod`** meters usage per HTTP page (up to 1,000 rows per page) regardless of symbol count or date span. Narrowing a recent fetch to 2 days for a single symbol costs the same single credit as fetching a full 1,000-row page across a batch of symbols, while losing free overlap that catches late exchange corrections. Meanwhile, older historical dates are mostly immutable except for occasional retroactive corporate-action adjustments or upstream data-quality fixes.
- **OpenExchangeRates** charges 1 request whether the caller filters to a single currency or requests the full currency sheet (including alternative/crypto currencies), and closed past historical dates are effectively immutable.
- **CoinMarketCap `/v2/cryptocurrency/quotes/latest`** exposes only point-in-time latest snapshots without historical backfill.
- Non-trading days (weekends and market holidays) legitimately return zero entries; without recording negative coverage, repeated queries over those dates would trigger endless redundant fetches.

## Decision

Implement coverage-tracked, provider-aware caching controlled by explicit per-query cache policies:

- **Coverage tracking (including negative coverage)**:
  - Record the date/time spans covered by each successful fetch (including empty responses) so non-trading days and holidays within a covered window are recognized as confirmed empty rather than cache misses.
- **Provider-aware upstream strategies**:
  - **Marketstack EOD**:
    - Treat multi-symbol batch queries as a first-class API (explicitly requested batches only—never silently piggybacking unrelated symbols from the database).
    - When recent data is stale, fetch a **full page (`limit = 1000`, descending)** across the stale symbols in the batch, capturing recent overlap at 1 page credit.
    - When older requested dates lack coverage, backfill full pages (`limit = 1000`) only for symbols with uncovered ranges, bounded at the uncovered boundary.
    - Support a two-tier freshness model: frequent _tail_ freshness for recent dates plus an optional low-priority _historical refresh_ cadence (staggered per symbol and guarded by a configurable quota reserve) that occasionally reloads full history (`PageLimit::All`) to pick up retroactive adjustments or upstream fixes without starving urgent fetches.
    - Where exact per-page throttling requires page-level control or pagination metadata, small strictly stateless additions to `marketfeed` are permitted.
  - **OpenExchangeRates**:
    - Always request the unfiltered full currency sheet (including alternative currencies) upstream for the same single API credit, applying symbol filtering only when reading from the cache.
    - Treat closed past `historical(date)` snapshots as permanently covered unless explicitly refreshed; govern `latest()` by configured freshness rules.
  - **CoinMarketCap**:
    - Accumulate timestamped `quotes/latest` snapshots in SQLite. Serve date-range queries from stored snapshots and trigger upstream fetches only when the latest snapshot exceeds configured freshness (batching requested symbols into a single call).
- **Explicit query policies & bitemporal reads**:
  - Support per-query policies: `CacheOrFetch`, `CacheOnly` (strictly offline), `ForceRefresh`, and `StaleOnThrottle`.
  - Default reads merge the latest stored version per natural key across all fetches (filling gaps from earlier or complementary fetches); `as_of` queries restrict reads to `first_fetched_at <= as_of` and never perform network I/O.

## Consequences

- **Positive**: Dramatically reduces upstream API credit consumption through multi-symbol batching, full-page overlap, full-sheet OXR caching, and negative coverage tracking.
- **Positive**: Captures late corrections and retroactive corporate-action updates without breaking bitemporal history or starving live queries.
- **Positive**: Offline/reproducible `as_of` reads and demand-driven live fetches share one coherent query model.
- **Trade-off**: Provider-specific fetch planners are more involved than a generic URL key-value cache and require dedicated test coverage per provider.
