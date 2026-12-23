# 0004. Pure Validation Diagnostics and Read-Only Cache Update Planning

## Status

Accepted

## Context

In earlier ad-hoc market-data pipelines, validation issues (such as cross-source discrepancies or stale series) were often emitted via unstructured `log::warn!` calls or mixed directly into save/update flows. Unstructured log warnings cannot be inspected reliably by calling libraries, CI gates, or AI agent skills, while coupling validation or symbol discovery to live HTTP fetching breaks offline determinism and violates Workspace Decision 0003 and Decision 0004.

At the same time, `marketfeed-cache` intentionally separates read-only queries (`MarketfeedCache`) from explicit per-provider updates (`SqliteCache::update_*`), requiring callers to supply the lists of Marketstack symbols, CoinMarketCap symbols/currencies, and OpenExchangeRates bases to refresh. Because `marketfeed-series` already owns the declarative configuration enumerating every symbol's upstream sources, duplicating symbol lists in a separate updater configuration would create drift.

## Decision

Implement validation as a pure, structured analysis pass and decouple upstream cache syncing via a pure, read-only update plan:

- **Pure, structured `ValidationReport`**:
  - Expose `validate` as a deterministic, offline function over configuration, cache reads (at explicit `now` and optional `as_of`), and composed tracks.
  - Emit a wire-serializable `ValidationReport` containing typed `Diagnostic` entries (`severity: Error | Warning | Info`, `symbol`, `track`, `code`, `date` / `date_range`, `message`, and structured details)—never logging warnings as a side effect.
  - Cover configuration integrity (duplicates, unknown/cyclic bases, inverted windows, invalid scales, non-contributing first sources), structural/value sanity (non-finite, `<= 0` prices/splits, negative dividends, `dividend >= close`), freshness (`max_age`), coverage gaps (`max_gap_days` over `Gap` runs and cache staleness), split-aware single-day cliff detection (evaluated on `SplitAdjusted` prices so recorded splits do not cause false positives), cross-source discrepancies (`validate` and `amend` sources beyond configurable relative tolerance), event frequency bounds, and provider `price_currency` metadata consistency.
- **Pure `CacheUpdatePlan` extraction**:
  - Provide a pure helper that inspects active (non-`skip`) source bindings across all or selected symbols in the declarative series config and returns a deduplicated, serializable `CacheUpdatePlan` (Marketstack symbols, CoinMarketCap symbols + conversion currencies, and OXR bases).
  - Keep execution of `SqliteCache::update_*` calls strictly outside `marketfeed-series` (in `marketfeed-cli` or downstream applications), preserving `marketfeed-series`'s read-only `MarketfeedCache` boundary.

## Consequences

- **Positive**: Validation is fast, repeatable, offline-safe, exhaustively unit-testable, and directly consumable by `marketfeed-cli validate` and automated agent remediation loops.
- **Positive**: Split-aware cliff detection catches missing splits and upstream price spikes immediately without false alarms on legitimate corporate actions.
- **Positive**: `CacheUpdatePlan` gives a single source of truth for which upstream symbols to sync without coupling `marketfeed-series` to HTTP clients, secrets, or SQLite writes.
- **Trade-off**: Callers that want both fresh upstream data and composed series invoke cache updates (using `CacheUpdatePlan`) as an explicit step before reading or validating series.
