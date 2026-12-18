# `marketfeed-cache` Specification

`marketfeed-cache` is the stateful persistence, demand-driven caching, quota throttling, and bitemporal historical archive crate in the [`marketfeed` workspace](../../SPEC.md).

## 1. Goals

- **Unified Local Persistence**: Store lossless typed records for every data source supported by `marketfeed`—both online REST providers (`Marketstack`, `CoinMarketCap`, `OpenExchangeRates`) and offline/imported formats (`Xetra`, `Investing.com`)—in a single embedded SQLite archive.
- **Complete Bitemporal & Audit Fidelity**: Preserve complete typed provider payloads (including fields not immediately projected into time series) alongside fetch timestamps and immutable fetch audit metadata, enabling both point-in-time (`as-of`) historical reconstruction and post-hoc investigation of upstream changes or failures.
- **Gap-Filling Default Views**: By default, merge observations across historical fetches by selecting the most recent version per natural key so gaps in one fetch are naturally covered by earlier or complementary fetches, unless an explicit `as-of` timestamp or audit view is requested.
- **Quota-Safe, Provider-Aware Caching**: Track coverage spans (including negative coverage for non-trading days or empty responses), batch multi-symbol queries, exploit full-page and full-sheet upstream responses, and support optional staggered historical reloads without exceeding configured provider rate limits or quota budgets.
- **Flexible Freshness, Throttling & Backoff**: Support both duration-based TTLs and timezone-aware cron schedules for freshness cutoffs and failure retries, persistent multi-window rate and quota accounting across short-lived processes, and graceful stale-data fallback that explicitly surfaces staleness and quota-induced gaps.
- **Lossless, Linear-Scan-Friendly Query Results**: Return chronologically ordered records with per-record provenance alongside canonical, non-overlapping coverage and gap spans so higher layers (such as `marketfeed-series`) can project onto fixed-step timelines in a single linear scan without forcing lossy bucketing into the cache layer.
- **Generic Historical Import**: Provide idempotent, provider-typed ingestion APIs for loading pre-existing historical datasets and offline CSV exports with explicit timestamps and provenance, without burning upstream API quotas or coupling to external storage formats.
- **Multi-Machine Server Seam**: Expose wire-serializable request/response models and a backend-agnostic cache interface so local SQLite usage and a future shared HTTP `marketfeed-server` remain interchangeable to callers.

## 2. Non-Goals & Architectural Boundaries

`marketfeed-cache` intentionally excludes higher-level domain and presentation concerns:

- **No Time-Series Normalization or Domain Transforms**: Cross-provider merging, symbol aliasing, fixed-step calendar bucketing, currency conversion, split/dividend adjustments, and data-quality workarounds belong in `marketfeed-series`.
- **No Data-Quality Validation Diagnostics**: Detecting outliers, missing trading days, or cross-provider discrepancies belongs in `marketfeed-series`.
- **No Network Server or Distributed Database Engine**: `marketfeed-cache` owns local embedded SQLite persistence and provider-client orchestration; multi-machine HTTP serving and remote request coalescing belong in `marketfeed-server`.
- **No Portfolio or User-State Concepts**: The crate remains strictly consumer-agnostic and models only objective market and FX provider records.
- **No Mandatory Async Runtime**: Public APIs remain synchronous and free of process-global state, while keeping storage/network I/O isolated at explicit boundaries for async wrappers.

## 3. Supported Data Sources & Natural Keys

`marketfeed-cache` persists untransformed typed records from `marketfeed` under explicit provider-specific natural keys:

| Category    | Source                | Stored Model              | Natural Observation Key             | Fetch / Coverage Model                                                                                                                                         |
| ----------- | --------------------- | ------------------------- | ----------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Online REST | **Marketstack**       | `MarketstackEodEntry`     | `(symbol, exchange, date)`          | Explicit multi-symbol batching; full-page recent fetches, uncovered-range backfill, and optional staggered historical reloads                                  |
| Online REST | **CoinMarketCap**     | `CoinmarketcapAssetQuote` | `(asset_id, observation_timestamp)` | Accumulated `quotes/latest` snapshots; date-range reads served from stored snapshots, latest tail governed by freshness                                        |
| Online REST | **OpenExchangeRates** | `OxrRates`                | `(base, endpoint_kind, timestamp)`  | Unfiltered full currency sheet (including alternative currencies) fetched upstream; closed historical dates cached permanently, `latest` governed by freshness |
| Offline CSV | **Xetra / Börse**     | `XetraEntry`              | `(source_key, date)`                | Imported with caller-supplied opaque `source_key`, explicit timestamp, and provenance                                                                          |
| Offline CSV | **Investing.com**     | `InvestingEntry`          | `(source_key, date)`                | Imported with caller-supplied opaque `source_key`, explicit timestamp, and provenance                                                                          |

For CoinMarketCap entries where `last_updated` is `None`, the response status timestamp (or fetch timestamp) serves as the `observation_timestamp` index key while preserving `last_updated: None` losslessly inside the stored payload.

## 4. Caching, Throttling & Persistence Model

- **SQLite Operational & Historical Store**: Runs in WAL mode with a configurable busy timeout for safe concurrent multi-process access, evolving via embedded forward-only SQL migrations gated by `PRAGMA user_version`.
- **Two Linked Storage Layers**:
  1. An immutable `fetches` audit log recording every live upstream attempt (including failures), import batch, request parameters, timestamp, provider-native cost, and covered range metadata.
  2. Per-provider content-deduplicated observation versions (`first_fetched_at`, `last_confirmed_at`, indexed query columns, and complete serialized payload) linked to fetches via a lightweight membership relation.
- **Declarative Policies**: Throttling limits, freshness rules (duration TTLs and timezone-aware cron schedules), historical reload reserves, and backoff policies are represented as serializable configuration types loadable from declarative files or constructed programmatically.
- **Query Policies & Result Envelope**: Callers control upstream behavior per query (`CacheOrFetch`, `CacheOnly`, `ForceRefresh`, `StaleOnThrottle`) and receive a structured `CacheResult` containing chronologically ordered `records` (with per-record fetch timestamp and origin), canonical `coverage` spans with freshness metadata, and canonical `gaps` detailing any uncovered spans (such as quota exhaustion with retry/reset times, offline mode, or upstream failures).

## 5. Invariants

All changes to `marketfeed-cache` must preserve the following invariants (in addition to all [workspace invariants](../../SPEC.md#4-workspace-invariants)):

1. **Lossless Provider Fidelity**: Every stored observation retains 100% of its typed `marketfeed` struct fields without dropping nullable entries, flattening multi-currency maps, or converting exact decimals to floating point.
2. **Atomic Fetch, Coverage & Quota Accounting**: Recording a fetch attempt, its coverage span, its observation versions, and its quota consumption executes atomically within a single SQLite transaction.
3. **Deterministic Bitemporal Reconstruction**: Querying with an `as_of` timestamp considers only records with `first_fetched_at <= as_of`, selecting the latest version per natural key at or before `as_of`, and never triggers upstream network requests.
4. **Chronological & Canonical Results**: Returned `records`, `coverage` spans, and `gaps` are strictly ordered chronologically, with `coverage` and `gaps` normalized to non-overlapping spans so downstream consumers can scan them linearly.
5. **Quota & Backoff Persistence**: Rate limits, multi-window quota budgets, and consecutive failure backoff states persist in SQLite across process invocations; imported records never consume upstream API quotas.
6. **Idempotent Imports**: Re-importing identical `(natural_key, recorded_at, payload)` observations does not create duplicate observation versions or corrupt existing bitemporal history.
7. **Safe Forward-Only Schema Evolution**: Opening a database with a `PRAGMA user_version` newer than supported by the library fails fast with a typed error; migrating sequentially across all schema versions produces a schema identical to fresh initialization.
8. **Wire-Ready & Backend-Agnostic Interface**: All public cache query inputs, `CacheResult` outputs, and policy/error metadata are cleanly serializable, and consumer-facing operations are exposed behind a backend-agnostic trait free of process-global state.

## 6. Design Decisions

Crate-specific architectural choices and their rationales are documented in [`decisions/`](./decisions/):

- [0001 — SQLite Bitemporal Storage, Deduplication, and Migrations](./decisions/0001-sqlite-bitemporal-storage-and-deduplication.md)
- [0002 — Demand-Driven Caching and Provider-Aware Fetch Strategies](./decisions/0002-demand-driven-caching-and-provider-fetch-strategies.md)
- [0003 — Persistent Throttling, Schedules, and Failure Backoff](./decisions/0003-persistent-throttling-schedules-and-backoff.md)
- [0004 — Lossless Cache Results, Generic Imports, and Server Seam](./decisions/0004-lossless-cache-results-generic-imports-and-server-seam.md)
