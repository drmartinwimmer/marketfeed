# 0002. SQLite Bitemporal Historical Storage and Declarative Configuration

## Status

Accepted

## Context

Supporting demand-driven caching, persistent quota throttling, reproducible historical state, and agent-configurable data-quality workarounds introduces two distinct persistence profiles:

1. **High-churn operational and historical records**: Raw/structured upstream fetch records with fetch timestamps, range-aware cache coverage, and cross-process quota usage ledgers. These require crash-safe atomic updates, indexed temporal queries, and point-in-time reconstruction.
2. **Low-churn human- and agent-authored configuration**: Throttling budgets, composed time-series definitions, and data-quality workarounds/overrides. These require clear readability, code-reviewable diffs, and version control.

Furthermore, historical reproducibility must support both **audit-log investigations** (inspecting complete provider payloads—including fields not currently projected into time series—alongside fetch timestamps) and **bitemporal (`as-of`) queries** (reconstructing historical state as known at a given past timestamp), while default queries should naturally merge the most recent complete observations across fetches so gaps in one fetch are covered by earlier or complementary fetches.

Downstream users may also hold pre-existing historical market data that needs to be imported into `marketfeed-cache` without coupling the workspace to external application schemas.

## Decision

Adopt a hybrid persistence model:

- **SQLite for operational & historical state (`marketfeed-cache`)**:
  - Store complete typed provider payloads (preserving all provider fields, even those not immediately needed by current time-series projections) together with fetch timestamps in an embedded SQLite database.
  - Persist cache metadata and quota/throttling ledgers transactionally in SQLite so short-lived CLI invocations and concurrent readers/writers share consistent state safely.
  - Support both latest-available gap-filling queries (default for stable fields) and `as-of` point-in-time reconstruction.
  - Expose generic, provider-typed import/ingestion interfaces in `marketfeed-cache` so external tools can load pre-existing historical datasets without coupling `marketfeed-cache` to any downstream storage format.
- **Declarative files for policies, compositions, and workarounds**:
  - Store throttling configurations, multi-source time-series definitions, and data-quality workarounds in plain, declarative, version-controllable files rather than inside the SQLite database.

## Consequences

- **Positive**: ACID transactions prevent corrupted quota counters and partial cache writes across process boundaries.
- **Positive**: SQLite enables fast temporal/range queries and straightforward ad-hoc debugging with standard tools, while retaining full provider payloads allows future analyses without re-fetching upstream APIs.
- **Positive**: Declarative workaround and series files remain clean, reviewable, and easy for both humans and AI agents to edit and commit.
- **Positive**: Generic import APIs keep `marketfeed-cache` decoupled from external storage formats.
- **Trade-off**: Embedding SQLite introduces a C dependency (`libsqlite3`) in `marketfeed-cache` (though `marketfeed` itself remains 100% pure Rust).
