# `marketfeed-cache` Specification

`marketfeed-cache` is the stateful persistence, cache management, quota throttling, and bitemporal historical archive crate in the [`marketfeed` workspace](../../SPEC.md).

## 1. Goals

- **Clean Separation of Cache Reads and Cache Updates**: Keep cache queries strictly read-only, deterministic, and local (never triggering live upstream network I/O), while exposing dedicated per-provider update operations that explicitly coordinate freshness, throttling, backoff, and upstream fetching.
- **Unified Local Persistence**: Store lossless typed records for every data source supported by `marketfeed`—both online REST providers (`Marketstack`, `CoinMarketCap`, `OpenExchangeRates`) and offline/imported formats (`Xetra`, `Investing.com`)—in a single embedded SQLite archive.
- **Complete Bitemporal & Audit Fidelity**: Preserve complete typed provider payloads (including fields not immediately projected into time series) alongside fetch timestamps and strongly typed fetch audit metadata, enabling both point-in-time (`as-of`) historical reconstruction and post-hoc investigation of upstream changes or failures.
- **Gap-Filling Default Views**: By default, merge observations across historical fetches by selecting the most recent version per natural key so gaps in one fetch are naturally covered by earlier or complementary fetches, unless an explicit `as-of` timestamp or audit view is requested.
- **Quota-Safe, Provider-Aware Updates**: Track coverage spans (including negative coverage for non-trading days or empty responses), batch multi-symbol updates, exploit full-page and full-sheet upstream responses through `marketfeed`'s transparent pagination abstractions, and enforce persistent multi-window rate limits, quota budgets, quota reserves, duration/cron schedules, and failure backoff without blocking sleeps.
- **Lossless, Linear-Scan-Friendly Query Results**: Return chronologically ordered records with per-record provenance alongside canonical, non-overlapping coverage and uncovered gap spans so higher layers (such as `marketfeed-series`) can project onto fixed-step timelines in a single linear scan without forcing lossy bucketing into the cache layer.
- **Generic Historical Import**: Provide idempotent, provider-typed ingestion APIs for loading pre-existing historical datasets and offline CSV exports with explicit timestamps and provenance, without burning upstream API quotas or coupling to external storage formats.
- **Multi-Machine Client/Server Seam**: Expose wire-serializable models and backend-agnostic cache traits (covering single-key and batched reads, audit queries, and idempotent imports) so local SQLite usage and `marketfeed-client` targeting `marketfeed-server` remain interchangeable to callers.

## 2. Non-Goals & Architectural Boundaries

`marketfeed-cache` intentionally excludes higher-level domain and presentation concerns:

- **No Live Network I/O During Reads**: Querying the cache never performs HTTP requests or mutates cache state.
- **No Blocking Sleeps for Throttling**: Throttle and backoff checks never sleep inside library calls; they surface `retry_after` timestamps immediately so callers (CLI, scheduler, or async server) decide how to wait or skip.
- **No Time-Series Normalization or Domain Transforms**: Cross-provider merging, symbol aliasing, fixed-step calendar bucketing, currency conversion, split/dividend adjustments, and data-quality workarounds belong in `marketfeed-series`.
- **No Data-Quality Validation Diagnostics**: Detecting outliers, missing trading days, or cross-provider discrepancies belongs in `marketfeed-series`.
- **No Network Server, HTTP Client Transport, or Distributed Database Engine**: `marketfeed-cache` owns local embedded SQLite persistence, provider update orchestration, backend-agnostic cache traits, and pure `serde` wire DTOs; HTTP client transport belongs in `marketfeed-client`, and multi-machine HTTP serving belongs in `marketfeed-server`.
- **No Portfolio or User-State Concepts**: The crate remains strictly consumer-agnostic and models only objective market and FX provider records.
- **No Mandatory Async Runtime**: Public APIs remain synchronous and free of process-global state, while keeping storage/network I/O isolated at explicit boundaries for async wrappers.

## 3. Supported Data Sources & Natural Keys

`marketfeed-cache` persists untransformed typed records from `marketfeed` under explicit provider-specific natural keys:

| Category    | Source                | Stored Model              | Natural Observation Key             | Update / Coverage Model                                                                                                                                        |
| ----------- | --------------------- | ------------------------- | ----------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Online REST | **Marketstack**       | `MarketstackEodEntry`     | `(symbol, exchange, date)`          | Explicit multi-symbol full-page recent updates (`PageLimit::Pages(1)`), plus explicit historical backfill/reload (`PageLimit::All`) guarded by quota reserve   |
| Online REST | **CoinMarketCap**     | `CoinmarketcapAssetQuote` | `(asset_id, observation_timestamp)` | Accumulated `quotes/latest` snapshots billed by `status.credit_count`; reads return stored snapshots in range                                                  |
| Online REST | **OpenExchangeRates** | `OxrRates`                | `(base, endpoint_kind, timestamp)`  | Unfiltered full currency sheet (including alternative currencies) fetched upstream; closed historical dates cached permanently, `latest` governed by freshness |
| Offline CSV | **Xetra / Börse**     | `XetraEntry`              | `(source_key, date)`                | Imported with caller-supplied opaque `source_key`, explicit timestamp, and provenance                                                                          |
| Offline CSV | **Investing.com**     | `InvestingEntry`          | `(source_key, date)`                | Imported with caller-supplied opaque `source_key`, explicit timestamp, and provenance                                                                          |

For CoinMarketCap entries where `last_updated` is `None`, the response status timestamp (or fetch timestamp) serves as the `observation_timestamp` index key while preserving `last_updated: None` losslessly inside the stored payload.

## 4. Caching, Throttling & Persistence Model

- **SQLite Operational & Historical Store**: Runs in WAL mode with a configurable busy timeout for safe concurrent multi-process access, evolving via embedded forward-only SQL migrations gated by `PRAGMA user_version`.
- **Two Linked Storage Layers**:
  1. An immutable `fetches` audit log recording every live upstream attempt (including failures), import batch, strongly typed request metadata, timestamp, provider-native cost, and covered range metadata.
  2. Per-provider content-deduplicated observation versions (`first_fetched_at`, `last_confirmed_at`, indexed query columns, and complete serialized payload) linked to fetches via a lightweight membership relation.
- **Declarative Policies**: Throttling limits, freshness rules (duration TTLs and timezone-aware cron schedules), quota reserves, and backoff strategies are represented as serializable configuration types loadable from declarative files or constructed programmatically.
- **Separated Reads & Updates**:
  - **Reads** take direct per-provider arguments (`symbol`/`base`/`source_key`, optional date/timestamp range, optional `as_of`) and return a chronologically sorted `CacheResult` containing `records` (with per-record fetch timestamp and origin), canonical `coverage` spans with freshness metadata, and canonical uncovered `gaps`.
  - **Updates** take an upstream provider client reference, explicit target symbols/ranges, a `RefreshMode` (`IfStale` or `Force`), and timestamp `now`, returning an `UpdateReport` detailing executed requests, stored versions, or why an update was skipped (already fresh, quota exceeded, or backoff active with `retry_after`).

## 5. Invariants

All changes to `marketfeed-cache` must preserve the following invariants (in addition to all [workspace invariants](../../SPEC.md#4-workspace-invariants)):

1. **Read/Write Separation**: Cache query methods never trigger upstream HTTP requests, never mutate SQLite state, and never require upstream client instances.
2. **Lossless Provider Fidelity**: Every stored observation retains 100% of its typed `marketfeed` struct fields without dropping nullable entries, flattening multi-currency maps, or converting exact decimals to floating point.
3. **Strongly Typed Database Serialization**: All JSON columns stored in SQLite (`payload_json`, `request_json`) serialize and deserialize through strongly typed `serde` Rust types rather than ad-hoc JSON construction.
4. **Atomic Fetch, Coverage & Quota Accounting**: Recording a fetch attempt, its coverage span, its observation versions, and its quota consumption executes atomically within a single SQLite transaction.
5. **Deterministic Bitemporal Reconstruction**: Querying with an `as_of` timestamp considers only records with `first_fetched_at <= as_of`, selecting the latest version per natural key at or before `as_of`.
6. **Chronological & Canonical Results**: Returned `records`, `coverage` spans, and `gaps` are strictly ordered chronologically, with `coverage` and `gaps` normalized to non-overlapping spans so downstream consumers can scan them linearly.
7. **Non-Blocking Persistent Quota & Backoff**: Rate limits, multi-window quota budgets, and consecutive failure backoff states persist in SQLite across process invocations without blocking sleeps; imported records never consume upstream API quotas.
8. **Idempotent Imports**: Re-importing identical `(natural_key, recorded_at, payload)` observations does not create duplicate observation versions or corrupt existing bitemporal history.
9. **Safe Forward-Only Schema Evolution**: Opening a database with a `PRAGMA user_version` newer than supported by the library fails fast with a typed error; migrating sequentially across all schema versions produces a schema identical to fresh initialization.
10. **Wire-Ready & Backend-Agnostic Cache Seam**: All public query outputs, audit/import/update reports, shared wire request/response DTOs, and policy/error metadata are cleanly serializable (`serde`) with zero HTTP transport dependencies, and consumer-facing cache operations (single-key/batched reads, audit queries, and idempotent imports) are exposed behind concise backend-agnostic traits free of process-global state.

## 6. Design Decisions

Crate-specific architectural choices and their rationales are documented in [`decisions/`](./decisions/):

- [0001 — SQLite Bitemporal Storage, Deduplication, and Migrations](./decisions/0001-sqlite-bitemporal-storage-and-deduplication.md)
- [0002 — Separated Cache Updates, Read-Only Queries, and Provider Fetch Strategies](./decisions/0002-demand-driven-caching-and-provider-fetch-strategies.md)
- [0003 — Persistent Non-Blocking Throttling, Schedules, and Failure Backoff](./decisions/0003-persistent-throttling-schedules-and-backoff.md)
- [0004 — Lossless Cache Results, Generic Imports, and Server Seam](./decisions/0004-lossless-cache-results-generic-imports-and-server-seam.md)
