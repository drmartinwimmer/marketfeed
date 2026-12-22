# 0003. Persistent Non-Blocking Throttling, Schedules, and Failure Backoff

## Status

Accepted

## Context

Market data providers enforce overlapping operational constraints: short-term burst rate limits (requests per second or minute), longer-term quota budgets (requests per day, rolling window, or calendar month, or variable `credit_count` consumption on CoinMarketCap), and market-hour cadences aligned to exchange timezones rather than fixed 24-hour intervals.

Because CLI invocations and batch jobs are short-lived processes, in-memory token buckets and retry counters reset on exit. At the same time, blocking `std::thread::sleep` inside library methods couples throttling to synchronous threads and stalls executors if wrapped by a future async service (`marketfeed-server`).

## Decision

Persist throttle ledgers, failure states, and backoff timers in SQLite, driven by declarative configuration, and keep all throttle/backoff checks strictly non-blocking:

- **Multi-window, provider-native quota accounting**:
  - Support configurable rolling (`Seconds`, `Minutes`, `Days`) and `CalendarMonth` quota rules per provider.
  - Meter usage in provider-native cost units: HTTP `requests_sent` for Marketstack, reported `status.credit_count` for CoinMarketCap, and requests for OpenExchangeRates.
  - Enforce an optional quota reserve threshold on Marketstack historical reloads so low-priority full-history refreshes never starve urgent recent updates.
- **Duration and timezone-aware cron schedules**:
  - Express freshness cutoffs and retry schedules either as simple durations (`MaxAgeSeconds`) or timezone-aware cron schedules (`Cron { expression, timezone }`), aligning naturally with exchange close times.
- **Persistent failure tracking & backoff**:
  - Record every failed upstream attempt in `fetches` for auditability and persist per-provider `last_failure_at`, `consecutive_failures`, and `retry_after` in SQLite.
  - Count HTTP responses that reached the upstream provider against throttle limits, and compute `retry_after` using a configurable `BackoffStrategy` (`FixedSeconds`, `Exponential`, or `Cron`).
- **Strictly non-blocking limit reporting**:
  - Never sleep inside library calls. When a quota window is full or backoff is active, update operations return cleanly with `retry_after` metadata (in `UpdateReport`) so callers—CLI tools, cron schedulers, or a future async `marketfeed-server`—decide whether to wait, skip, or surface the gap.

## Consequences

- **Positive**: Quota caps and backoff timers remain accurate across short-lived CLI runs and concurrent processes.
- **Positive**: Zero hidden sleeps keeps library methods deterministic, fast to test, and directly safe to call inside future async services.
- **Positive**: Callers receive structured `retry_after` timestamps and uncovered range details instead of opaque failures.
- **Trade-off**: Callers wishing to retry after a short burst limit must handle waiting at the application/CLI/server boundary.
