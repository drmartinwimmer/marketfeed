# `marketfeed-series` Specification

`marketfeed-series` is the normalized time-series construction, adjustment, foreign-exchange conversion, declarative workaround, and pure validation crate in the [`marketfeed` workspace](../../SPEC.md).

## 1. Goals

- **On-Demand, Pure Time-Series Construction**: Build normalized multi-track time series purely in memory from any [`MarketfeedCache`](../marketfeed-cache/SPEC.md) backend and declarative JSON configuration, keeping SQLite as the single operational store and enabling deterministic point-in-time (`as-of`) reconstruction without maintaining materialized derived files on disk.
- **Dense Fixed-Step Daily Timeline with Explicit Gap Semantics**: Project daily price series onto a contiguous fixed-step calendar-day timeline (`Present(f64) | NoTrading | Gap`) in a single `O(N + days)` linear scan over `marketfeed-cache`'s canonical `records`, `coverage`, and `gaps`, distinguishing trading days, confirmed non-trading days, and unfetched cache gaps.
- **Finite Floating-Point Analytical Arithmetic**: Convert stored exact-decimal cache observations into finite `f64` values at the series-construction boundary so multiplication- and division-heavy calculations (split/dividend adjustments, FX cross-rates, scaling factors, and relative anomaly checks) execute cleanly and efficiently without decimal scale overflow or precision loss across chained divisions, while rejecting non-finite (`NaN` / `±∞`) values.
- **Multi-Track Composition & Explicit Adjustment Modes**: Compose daily prices (`day`), corporate dividends (`dividend`), and stock splits (`split`) per configured symbol, deriving backward-propagated multiplicative adjustment factors supporting `Raw`, `SplitAdjusted`, and `TotalReturn` (splits + dividends) series views.
- **Strict Exact-Date FX Conversion & Explicit Point Lookups**: Model currencies inside the same symbol-and-base denomination graph and perform strict exact-date FX conversion on series (propagating `NoTrading` and `Gap` rather than silently carrying forward stale rates), while providing explicit nearest-prior lookup helpers for single-date valuation queries.
- **Declarative Multi-Source Composition & Auditable Workarounds**: Express source precedence (`Skip`, `Validate`, `Amend`, `Overwrite`), date windows, scaling factors, date exclusions, pre-split-adjusted source normalization, inline manual entries, and structured `note`/`reason` explanations in version-controllable JSON files (supporting multi-file directory merging).
- **Pure, Structured Validation Diagnostics**: Expose a deterministic, side-effect-free validation pass returning wire-serializable diagnostics (severity, symbol, track, date/range, diagnostic kind, and context) suitable for both human operators and AI agent remediation loops.
- **Read-Only Upstream Sync Planning**: Derive deduplicated upstream provider targets (`Marketstack`, `CoinMarketCap`, `OpenExchangeRates`) purely from declarative series configuration so higher layers (`marketfeed-cli` or downstream applications) can drive explicit `marketfeed-cache` updates without `marketfeed-series` performing network I/O or mutating cache state.

## 2. Non-Goals & Architectural Boundaries

`marketfeed-series` intentionally excludes storage ownership, live fetching, and application-specific user state:

- **No Live Network I/O or Cache Mutation**: All data access flows read-only through the `MarketfeedCache` trait; the crate never issues HTTP requests, runs throttlers, or writes to SQLite.
- **No Materialized Derived Disk Storage**: Composed series are computed on demand from cache observations and declarative config rather than persisted as separate derived JSON caches.
- **No Silent Auto-Healing**: Upstream data defects are surfaced via structured validation diagnostics and remediated through explicit, reviewable declarative workarounds rather than mutated heuristically.
- **No Portfolio or User-State Modeling**: Accounts, holdings, transactions, tax lots, and trading strategies belong strictly in downstream consumers.
- **No Mandatory Async Runtime or Global State**: All public APIs remain synchronous, accept explicit `now`/`as_of` timestamps and cache/config handles, and avoid process-global or thread-local state.

## 3. Domain Model & Track Architecture

### 3.1 Symbol Registry & Denomination Graph

Declarative configuration defines a registry of symbols, each with:

- **`symbol`**: Unique canonical identifier (e.g., `"AAPL"`, `"EUR"`, `"USD"`).
- **`base`**: Denomination symbol (default `"USD"`). A root currency references itself (`base == symbol`); any other currency is priced as the value of 1 unit of `symbol` expressed in `base`.
- **`display`** _(optional)_: Human-friendly label; also registered as a resolvable alias when distinct from `symbol`.
- **`aliases`** _(optional)_: Alternative lookup identifiers resolving to the canonical symbol.

Canonical symbols and aliases must be globally unique across merged configuration files; duplicates fail fast during configuration validation.

### 3.2 Multi-Track Series Model

Each configured symbol exposes up to four tracks:

| Track            | Representation                                                        | Semantics                                                                                                                  |
| ---------------- | --------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------- |
| **`day`**        | Dense fixed-step calendar timeline (`DailySeries`)                    | Contiguous daily slots starting at `start_date`: `Present(f64)`, `NoTrading` (covered with no trade), or `Gap` (uncovered) |
| **`dividend`**   | Sparse chronological event series (`EventSeries`, `(NaiveDate, f64)`) | Strictly ascending positive per-share dividend payouts on ex-dividend dates                                                |
| **`split`**      | Sparse chronological event series (`EventSeries`, `(NaiveDate, f64)`) | Strictly ascending positive split ratios (`!= 1.0`, e.g., `4.0` for a 4-for-1 split, `0.1` for a 1-for-10 reverse split)   |
| **`adjustment`** | Derived chronological factor series (`EventSeries`)                   | Backward-propagated multiplicative adjustment factors computed from `day`, `dividend`, and `split`                         |

`DailySeries` stores `(start_date: NaiveDate, slots: Vec<DaySlot>)` so any date offset resolves in `O(1)` while iteration, FX alignment, adjustment application, and validation run in a single linear pass.

### 3.3 Adjustment Modes

Daily price queries and iterators accept an explicit `AdjustmentMode`:

- **`Raw`**: Unadjusted daily close prices as composed on the `day` track.
- **`SplitAdjusted`**: Historical prices scaled by backward-cumulative split factors (`1.0 / split_ratio` applied to all dates strictly prior to each split date), preserving price continuity across splits without folding in cash dividends.
- **`TotalReturn`**: Historical prices scaled by backward-cumulative combined split and dividend factors—where a dividend `d` on date `t` with unadjusted close `c` contributes factor `(c - d) / c`, multiplied by `1.0 / split_ratio` if a split also occurs on date `t`, applied to all dates strictly prior to `t`.

Adjustment factors are always anchored at `1.0` on and after the latest corporate action date so the most recent price matches the current unadjusted market price.

## 4. Multi-Source Composition & Declarative Workarounds

Declarative configuration is defined as `serde`-serializable Rust structs with strict `deny_unknown_fields` validation and loaded from JSON (`series.json` and/or deterministic lexicographical merging of `*.json` fragments in a directory).

### 4.1 Source Bindings

Each track (`day`, `dividend`, `split`) declares an ordered list of source inputs projected from `MarketfeedCache` or declared inline:

| Source Kind               | Supported Tracks           | Projection Rules                                                                                                                                      |
| ------------------------- | -------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| **`marketstack_eod`**     | `day`, `dividend`, `split` | Filters by `symbol` (and optional `exchange`); projects `close` (`day`), `dividend > 0` (`dividend`), and `split_factor != 1` (`split`) onto UTC date |
| **`coinmarketcap_quote`** | `day`                      | Filters by `symbol`, target `convert` currency, and optional `asset_id`; selects the latest quote snapshot per UTC calendar day                       |
| **`oxr`**                 | `day`                      | Reads `OxrRates` for `oxr_base` (default `"USD"`); computes `1 / rate(currency)` (or cross-rate `rate(target_base) / rate(currency)`) per UTC day     |
| **`xetra`**               | `day`                      | Reads imported `XetraEntry` records for `source_key`; projects `close` price onto entry date                                                          |
| **`investing`**           | `day`                      | Reads imported `InvestingEntry` records for `source_key`; projects `price` (close) onto entry date                                                    |
| **`manual`**              | `day`, `dividend`, `split` | Inline declarative `(date, value)` points authored in JSON for missing splits, dividends, or targeted price overrides                                 |

### 4.2 Combination Modes & Per-Source Workarounds

Sources are folded in declared order, each carrying explicit composition controls and workarounds:

- **`mode`**:
  - `skip`: Ignore this source completely (retaining the declaration for auditability).
  - `validate`: Do not alter the composed track; record structured discrepancy and missing-point diagnostics during validation.
  - `amend` _(default)_: Fill slots/dates that are not yet `Present`; on overlapping `Present` dates, retain the earlier value and record discrepancy diagnostics when values diverge beyond configured tolerance.
  - `overwrite`: Replace existing values on dates where this source provides a `Present` value (and fill missing dates).
- **Date windowing (`earliest`, `latest`)**: Inclusive calendar-date bounds restricting which observations from the source participate in composition and validation.
- **Scaling (`scale: Option<f64>`)**: Multiplicative finite positive scale factor applied to source values (e.g., `0.01` to normalize sub-unit quotes such as pence to major currency units).
- **Exclusions (`exclude_dates`, `exclude_ranges`)**: Explicit dates or inclusive date ranges dropped from the source before folding (e.g., excluding known corrupt upstream spikes without mutating SQLite).
- **Pre-split-adjusted normalization (`split_adjusted: bool`, `day` track only)**: Declares that an input price source (such as a pre-split-adjusted CSV export) already has historical splits baked into its prices; `marketfeed-series` un-adjusts those prices forward using the symbol's composed `split` track onto the canonical unadjusted `day` baseline before folding, preventing double-adjustment when `SplitAdjusted` or `TotalReturn` mode is applied.
- **Structured documentation (`note` / `reason`)**: Optional human- and agent-authored explanation fields on sources, exclusions, and manual entries that round-trip cleanly through JSON serialization.

When folding multiple `day` sources onto a dense `DailySeries`, slot precedence follows: `Present` beats `NoTrading`, which beats `Gap` (so a date confirmed empty by any covering source is `NoTrading`, and remains `Gap` only if uncovered across all active sources).

## 5. FX Conversion & Resampling

- **Strict Exact-Date Series Conversion**: Converting a `DailySeries` from its symbol's `base` currency to a target currency `to` aligns daily slots by exact calendar date across the denomination graph (identity when `from == to`, direct conversion when one side is the shared root base, or two-leg conversion through a common base currency). A converted slot is `Present(converted)` only if the source price and every required FX rate are `Present` on that exact date; otherwise `Gap` propagates over `NoTrading`. Disconnected or cyclic denomination graphs return a typed error.
- **Explicit Nearest-Date Point Lookups**: Point query helpers (`price_near`, `exchange_rate_near`) resolve a single `NaiveDate` by returning the exact `Present` slot if available, falling back to the nearest earlier `Present` slot (or earliest available `Present` slot if querying prior to series start), and returning both the resolved value and its actual observation date so callers observe any carry-forward explicitly.
- **Calendar Resampling**: Pure resampling helpers downsample `DailySeries` to `Day`, `Week` (Monday-anchored), `Month`, or `Year` granularity (configurable first- or last-`Present` observation per period) for concise inspection and CLI queries.

## 6. Pure Validation Analysis & Upstream Update Planning

### 6.1 Pure Validation Pass

`validate` executes deterministically and offline over the configured registry, cache reads (at an explicit `now` and optional `as_of`), and composed tracks, returning a wire-serializable `ValidationReport` containing typed `Diagnostic` records (`severity: Error | Warning | Info`, `symbol`, `track`, `code`, `date` / `date_range`, `message`, and structured details):

- **Configuration integrity**: Duplicate symbols/aliases, unresolved or cyclic `base` references, inverted date windows, invalid scales (`<= 0` or non-finite), symbols with empty source lists, or a first active source configured with `mode: validate`.
- **Value & structural sanity**: Non-finite values, non-positive prices or split ratios (`<= 0`), negative dividends, dividends greater than or equal to the unadjusted close price on the same date, or ordering violations.
- **Freshness & coverage**: Per-track configurable `max_age` (`Days`, `Months`, `Years` evaluated against explicit `now`), consecutive `Gap` runs exceeding a configurable `max_gap_days` threshold, and cache freshness staleness surfaced from `CacheResult`.
- **Split-aware cliff / jump detection**: Single-day relative price moves exceeding a configurable threshold evaluated on `SplitAdjusted` prices so recorded splits do not trigger false alarms while unrecorded splits or bad ticks surface immediately.
- **Cross-source discrepancies**: Value mismatches and missing points discovered by `validate` and `amend` sources beyond a configurable relative tolerance (`discrepancy_tolerance`).
- **Event frequency & metadata consistency**: Configurable minimum/maximum event counts per rolling/calendar window (e.g., dividend cadence checks) and upstream currency checks comparing provider `price_currency` metadata (when present) against the symbol's configured `base`.

### 6.2 Upstream Update Planning

To bridge declarative series definitions with `marketfeed-cache`'s explicit per-provider update methods without introducing network I/O into `marketfeed-series`, the crate provides a pure planning function (`CacheUpdatePlan`) that inspects the active (non-`skip`) sources across all or selected symbols and emits deduplicated:

- Marketstack EOD symbols
- CoinMarketCap `(symbol, convert)` sets
- OpenExchangeRates base currencies

Callers (`marketfeed-cli` or downstream applications) consume this plan to drive `SqliteCache::update_*` calls explicitly.

## 7. Invariants

All changes to `marketfeed-series` must preserve the following invariants (in addition to all [workspace invariants](../../SPEC.md#4-workspace-invariants)):

1. **Read-Only Cache Boundary**: `marketfeed-series` accesses market data exclusively through the `MarketfeedCache` trait and never performs live network I/O, mutates SQLite, or writes derived files to disk.
2. **Finite Floating-Point Series Values**: All numeric values inside composed series (`day`, `dividend`, `split`, `adjustment`) and configuration transforms (`scale`, manual points) are finite `f64` values; `NaN` and `±∞` are rejected explicitly with typed errors or diagnostics.
3. **Dense Fixed-Step Daily Representation**: Every `DailySeries` covers a contiguous calendar-day range with explicit `Present(f64) | NoTrading | Gap` slots projected in linear time from chronologically ordered `CacheResult` envelopes.
4. **Deterministic Bitemporal Views**: Evaluating series construction or validation with a given `(cache_state, config, as_of, now)` always produces byte-identical, deterministic results.
5. **Exact Three-Mode Adjustment Semantics**: `Raw`, `SplitAdjusted`, and `TotalReturn` modes compute backward-propagated cumulative factors anchored at `1.0` after the final corporate action, and `split_adjusted: true` inputs are normalized once onto the unadjusted baseline so splits are never double-applied.
6. **Strict Exact-Date FX Conversion on Series**: Series FX conversion aligns dates strictly without silent carry-forward, propagates `Gap` over `NoTrading`, and fails fast on cyclic or disconnected base-currency graphs.
7. **Schema-Validated Declarative JSON**: Configuration structs enforce `deny_unknown_fields`, preserve structured `note`/`reason` workaround annotations across serialization round-trips, and merge multi-file directories in deterministic sorted order.
8. **Pure, Wire-Serializable Diagnostics**: Validation emits structured `ValidationReport` data without logging side effects, network calls, or config mutations; all public series outputs, diagnostics, and update plans derive `Serialize` and `Deserialize`.
9. **Sync-First & Async-Ready Design**: No mandatory async runtime, no process-global state, and explicit injection of time (`now`, `as_of`) and cache backends.

## 8. Design Decisions

Crate-specific architectural choices and their rationales are documented in [`decisions/`](./decisions/):

- [0001 — Dense Fixed-Step Daily Timeline and Finite `f64` Analytical Math](./decisions/0001-dense-daily-timeline-and-finite-f64-math.md)
- [0002 — Declarative JSON Composition, Multi-File Merging, and Auditable Workarounds](./decisions/0002-declarative-json-composition-and-workarounds.md)
- [0003 — Three-Mode Price Adjustments and Strict Exact-Date FX Conversion](./decisions/0003-three-mode-adjustments-and-strict-fx-conversion.md)
- [0004 — Pure Validation Diagnostics and Read-Only Cache Update Planning](./decisions/0004-pure-validation-diagnostics-and-update-planning.md)
