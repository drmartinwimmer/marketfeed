# 0001. SQLite Bitemporal Storage, Deduplication, and Migrations

## Status

Accepted

## Context

`marketfeed-cache` must persist complete typed market records across all online providers and offline CSV formats while simultaneously supporting:

1. Exact bitemporal (`as-of`) reconstruction and audit-log inspection of past fetches.
2. Frequent overlapping full-page fetches without unbounded database growth.
3. Transactional consistency across fetch logs, coverage metadata, observations, and persistent quota counters—even across concurrent short-lived CLI processes.
4. Safe, predictable schema evolution over a long-lived local historical archive.

Storing fetch logs in a separate flat file outside SQLite risks crash-induced divergence between fetch/quota records and stored observations, and prevents indexed SQL joins for coverage and quota calculations. Conversely, storing every duplicate row verbatim on every overlapping daily fetch bloats disk usage unnecessarily.

## Decision

Use a single embedded SQLite database (WAL mode with a configurable busy timeout) structured around two linked table layers and explicit forward-only migrations:

- **Immutable `fetches` table in SQLite**:
  - Record every live upstream request (succeeded or failed) and every import batch inside SQLite with normalized request metadata, `fetched_at` timestamp, origin (`LiveFetch` vs. `Import`), provenance label, provider-native cost, outcome/error details, and covered range metadata.
  - Keep `fetches`, observation inserts, and quota updates inside one ACID transaction.
- **Content-deduplicated observation versions + fetch membership links**:
  - Store per-provider observations in dedicated tables containing indexed query columns plus a complete lossless serialized typed struct (`payload_json`).
  - Deduplicate identical `(natural_key, payload)` versions by tracking `first_fetched_at` and advancing `last_confirmed_at` on unchanged re-fetches, inserting a new version only when the payload changes.
  - Maintain a lightweight `(fetch_id, observation_id)` join relation so exact per-fetch membership remains fully auditable.
- **Explicit provider natural keys**:
  - **Marketstack EOD**: `(symbol, exchange, date)` (also indexed on `(symbol, date)`), distinguishing multi-exchange listings cleanly.
  - **CoinMarketCap**: `(asset_id, observation_timestamp)` (also indexed on `symbol`), preserving all assets sharing a ticker symbol; when `last_updated` is `None`, fall back to `status.timestamp` (or `fetched_at`) for the key column while keeping `last_updated: None` inside `payload_json`.
  - **OpenExchangeRates**: unified table tagged by endpoint kind (`Latest` vs. `Historical`), keyed by `(base, endpoint_kind, timestamp)`.
  - **Offline CSV (`Xetra`, `Investing.com`)**: full lossless `XetraEntry` and `InvestingEntry` structs keyed by `(source_key, date)` with an opaque caller-supplied `source_key`.
- **Forward-only embedded SQL migrations via `PRAGMA user_version`**:
  - Manage schema upgrades with versioned, transactional SQL migration steps rather than automatic declarative schema diffing (which cannot safely distinguish column renames from destructive drop/add operations or express data backfills in SQLite).
  - Fail fast with a typed error if an existing database has a `user_version` newer than the running library.
  - Verify via automated tests that migrating sequentially from `v1` to `vN` yields an identical schema to initializing fresh at `vN`.

## Consequences

- **Positive**: One self-contained `.sqlite` file guarantees atomic fetch/observation/quota state and enables direct SQL inspection and audit joins.
- **Positive**: Content deduplication keeps disk usage compact across daily overlapping full-page fetches without losing `as-of` fidelity or per-fetch membership.
- **Positive**: Storing the full serialized provider struct in `payload_json` means adding new optional fields to `marketfeed` types requires zero SQLite schema migrations.
- **Trade-off**: Explicit SQL migrations require manual migration scripts when adding new tables or indexed columns, and embedding SQLite adds a C library dependency to `marketfeed-cache`.
