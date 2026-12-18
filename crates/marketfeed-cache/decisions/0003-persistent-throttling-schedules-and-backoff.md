# 0003. Persistent Throttling, Schedules, and Failure Backoff

## Status

Accepted

## Context

Market data providers enforce overlapping operational constraints: short-term burst rate limits (requests per second or minute), longer-term quota budgets (requests per day, rolling window, or calendar month, or variable `credit_count` consumption on CoinMarketCap), and market-hour cadences aligned to exchange timezones rather than fixed 24-hour intervals.

Because CLI invocations and batch jobs are short-lived processes, in-memory token buckets and retry counters reset on exit. Furthermore, when an upstream provider returns HTTP 429 or transient 5xx errors, repeated runs must back off cleanly instead of burning remaining quota or hammering a failing endpoint, while callers that can tolerate stale data should be able to degrade gracefully with clear visibility into what was skipped.

## Decision

Persist throttle ledgers, failure states, and backoff timers in SQLite, driven by declarative configuration supporting both durations and timezone-aware cron schedules:

- **Multi-window, provider-native quota accounting**:
  - Support configurable short-window rate limits (seconds/minutes) and long-window quota budgets (day, rolling window, calendar month) per provider.
  - Meter usage in provider-native cost units: HTTP pages for Marketstack, reported `status.credit_count` for CoinMarketCap (with conservative pre-flight reservation reconciled post-response), and requests for OpenExchangeRates.
  - Support an optional quota reserve threshold so low-priority periodic historical reloads only execute when spare budget exceeds the reserve.
- **Duration and timezone-aware cron schedules**:
  - Allow both freshness cutoffs and failure retry schedules to be expressed either as simple durations (e.g., `max_age`) or as timezone-aware cron schedules (e.g., daily after exchange close in `America/New_York` or `Europe/Berlin`), preventing clock drift across trading days.
- **Persistent failure tracking & backoff**:
  - Record every failed upstream attempt in `fetches` for auditability and persist per-provider (or per-scope) `last_failure`, `consecutive_failures`, and `retry_after` state in SQLite.
  - Count HTTP responses that reached the upstream provider against throttle limits, and enforce configurable retry backoff (fixed cooldown, exponential backoff, retry cron schedule, and honoring HTTP `Retry-After` headers when present).
- **Explicit limit behavior & graceful degradation**:
  - Short-window rate limits may wait up to a configurable maximum wait duration before failing or degrading.
  - Long-window quota exhaustion (or exceeded wait bounds) either returns a typed `QuotaExceeded` error (with next reset/retry timestamp) or falls back to stale cached data under `CachePolicy::StaleOnThrottle`, always reporting staleness and uncovered quota gaps in the returned `CacheResult`.

## Consequences

- **Positive**: Quota caps and backoff timers remain accurate across short-lived CLI runs and concurrent processes.
- **Positive**: Timezone-aware cron freshness aligns naturally with exchange close times without manual scheduling loops.
- **Positive**: Callers and downstream validation pipelines receive structured visibility into quota-induced gaps and stale reads instead of silent omissions.
- **Trade-off**: Supporting timezone-aware cron schedules introduces lightweight calendar/timezone parsing dependencies in `marketfeed-cache` (isolated from the stateless `marketfeed` core crate).
