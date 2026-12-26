# 0004. Pure Validation Diagnostics and Read-Only Cache Update Planning

## Status

Accepted

## Context

In earlier ad-hoc market-data pipelines, validation issues (such as cross-source discrepancies or stale series) were often emitted via unstructured `log::warn!` calls or mixed directly into save/update flows. Unstructured log warnings cannot be inspected reliably by calling libraries, CI gates, or AI agent skills, while coupling validation or symbol discovery to live HTTP fetching breaks offline determinism and violates Workspace Decision 0003 and Decision 0004.

At the same time, `marketfeed-cache` intentionally separates read-only queries (`MarketfeedCache`) from explicit per-provider updates (`SqliteCache::update_*`), requiring callers to supply the lists of Marketstack symbols, CoinMarketCap symbols/currencies, and OpenExchangeRates bases to refresh. Because `marketfeed-series` already owns the declarative configuration enumerating every symbol's upstream sources, duplicating symbol lists in a separate updater configuration would create drift.

## Decision

Implement validation as a pure, rule-centered analysis pass and decouple upstream cache syncing via a pure, read-only update plan:

- **Pure, structured `ValidationReport`**:
  - Expose `validate` as a deterministic, offline function over configuration, cache reads (at explicit `now` and optional `as_of`), and composed tracks, organized into independent rule submodules taking iterators over series or sources.
  - Emit a wire-serializable `ValidationReport` containing typed `ValidationDiagnostic` entries wrapping `thiserror`-formatted per-rule `RuleDiagnostic` payloads (`severity: Error | Warning | Info`, `symbol`, `track`, `message`, and structured kind/details)—never logging warnings as a side effect.
  - Cover configuration integrity (duplicates, unknown/cyclic/overly-deep bases, inverted windows, invalid scales, empty contributing source lists), value sanity (`<= 0` prices/splits, negative dividends, `dividend >= close`), freshness (`max_age`), coverage gaps (`max_gap_days` over `O(spans)` uncovered gap runs), split-aware single-day cliff detection (evaluated on `SplitAdjusted` prices so recorded splits do not cause false positives), cross-source discrepancies across overlapping contributing sources and `validate_sources` beyond configurable relative tolerance, event frequency bounds, and provider `price_currency` metadata consistency.
- **Pure `CacheUpdatePlan` extraction**:
  - Provide a pure helper that inspects all configured contributing and validation source bindings across all or selected symbols in the declarative series config and returns a deduplicated, serializable `CacheUpdatePlan` (Marketstack symbols, CoinMarketCap symbols + conversion currencies, and OXR bases).
  - Keep execution of `SqliteCache::update_*` calls strictly outside `marketfeed-series` (in `marketfeed-cli` or downstream applications), preserving `marketfeed-series`'s read-only `MarketfeedCache` boundary.

## Consequences

- **Positive**: Validation is fast, repeatable, offline-safe, rule-modular, exhaustively unit-testable, and directly consumable by `marketfeed-cli validate` and automated agent remediation loops.
- **Positive**: Split-aware cliff detection catches missing splits and upstream price spikes immediately without false alarms on legitimate corporate actions.
- **Positive**: `CacheUpdatePlan` gives a single source of truth for which upstream symbols to sync without coupling `marketfeed-series` to HTTP clients, secrets, or SQLite writes.
- **Trade-off**: Callers that want both fresh upstream data and composed series invoke cache updates (using `CacheUpdatePlan`) as an explicit step before reading or validating series.
