# `marketfeed-series` Specification

`marketfeed-series` is the normalized time-series construction, adjustment, foreign-exchange conversion, declarative workaround, and pure validation crate in the [`marketfeed` workspace](../../SPEC.md).

## 1. Goals

- **On-Demand, Pure Time-Series Construction**: Build normalized multi-track time series purely in memory from any [`MarketfeedCache`](../marketfeed-cache/SPEC.md) backend and declarative JSON configuration, keeping SQLite as the single operational store and enabling deterministic point-in-time (`as-of`) reconstruction without maintaining materialized derived files on disk.
- **Sparse Strictly-Sorted Time Series with Explicit Coverage Semantics**: Represent observations as compact, strictly ascending `(date, f64)` series (`TimeSeries`) guaranteed sorted and duplicate-free by construction, paired on the `day` track with canonical disjoint cache coverage spans (`DailySeries`) so callers distinguish trading observations (`Present(f64)`), confirmed non-trading days (`NoTrading`), and unfetched cache gaps (`Gap`) without materializing weekend/holiday slots.
- **Finite Floating-Point Analytical Arithmetic**: Convert stored exact-decimal cache observations into finite `f64` values at the series-construction boundary so multiplication- and division-heavy calculations (split/dividend adjustments, FX cross-rates, scaling factors, and relative anomaly checks) execute cleanly and efficiently without decimal scale overflow or precision loss across chained divisions, while rejecting non-finite (`NaN` / `±∞`) values.
- **Multi-Track Composition & Explicit Adjustment Modes**: Compose daily prices (`day`), corporate dividends (`dividend`), and stock splits (`split`) per configured symbol, deriving backward-propagated multiplicative adjustment factors supporting `Raw`, `SplitAdjusted`, and `TotalReturn` (splits + dividends) series views.
- **Strict Exact-Date FX Conversion & Explicit Point Lookups**: Model currencies inside the same symbol-and-base denomination graph (single-hop currencies under shared root currencies) and perform strict exact-date FX conversion on series (intersecting coverage spans so `Gap` propagates over `NoTrading` rather than silently carrying forward stale rates), while providing explicit nearest-prior lookup helpers for single-date valuation queries.
- **Declarative Priority-Ordered Composition & Auditable Workarounds**: Express source precedence via first-wins ordering, separate `validate_sources` for reference cross-checking, date windows, scaling factors, date exclusions, pre-split-adjusted source normalization, inline manual entries, and structured `note`/`reason` explanations in version-controllable JSON files (supporting multi-file directory merging).
- **Pure, Structured Validation Diagnostics**: Expose a deterministic, side-effect-free validation pass returning wire-serializable diagnostics (severity, symbol, track, code, date/range, message, and typed details) suitable for both human operators and AI agent remediation loops.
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
- **`base`**: Denomination symbol (default `"USD"`). A root currency references itself (`base == symbol`); any other currency references a root currency directly and is priced as the value of 1 unit of `symbol` expressed in `base`. Instruments (equities, ETFs, crypto) may reference any root or single-hop currency as their `base`.
- **`display`** _(optional)_: Human-friendly label; also registered as a resolvable alias when distinct from `symbol`.
- **`aliases`** _(optional)_: Alternative lookup identifiers resolving to the canonical symbol.

Canonical symbols and aliases must be globally unique across merged configuration files; duplicates, cycles, missing bases, and multi-hop currency chains fail fast during configuration validation.

### 3.2 Multi-Track Series Model

Each configured symbol exposes up to four tracks:

| Track            | Representation                                                                               | Semantics                                                                                                                                       |
| ---------------- | -------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| **`day`**        | Sparse strictly ascending `TimeSeries` + disjoint `coverage: Vec<DateRange>` (`DailySeries`) | Strictly ascending `(NaiveDate, f64)` closing prices paired with canonical coverage spans distinguishing `Present(f64)`, `NoTrading`, and `Gap` |
| **`dividend`**   | Sparse strictly ascending `TimeSeries`                                                       | Strictly ascending positive per-share dividend payouts on ex-dividend dates                                                                     |
| **`split`**      | Sparse strictly ascending `TimeSeries`                                                       | Strictly ascending positive split ratios (`!= 1.0`, e.g., `4.0` for a 4-for-1 split, `0.1` for a 1-for-10 reverse split)                        |
| **`adjustment`** | Derived strictly ascending `TimeSeries`                                                      | Backward-propagated multiplicative adjustment factors computed from `day`, `dividend`, and `split`                                              |

Both `TimeSeries` and `DailySeries` enforce strictly ascending, unique dates by construction (`try_new`, streaming builders, and `Deserialize`), enabling `O(log N)` lookups (`value_at`, `slot_at`, `point_near`), `O(spans)` gap computation (`gaps()`), and streaming `PointZip` joins.

### 3.3 Adjustment Modes

Daily price queries accept an explicit `AdjustmentMode`:

- **`Raw`**: Unadjusted daily close prices as composed on the `day` track.
- **`SplitAdjusted`**: Historical prices scaled by backward-cumulative split factors (`1.0 / split_ratio` applied to all dates strictly prior to each split date), preserving price continuity across splits without folding in cash dividends.
- **`TotalReturn`**: Historical prices scaled by backward-cumulative combined split and dividend factors—where a dividend `d` on date `t` with unadjusted close `c` contributes factor `(c - d) / c`, multiplied by `1.0 / split_ratio` if a split also occurs on date `t`, applied to all dates strictly prior to `t`.

Adjustment factors are always anchored at `1.0` on and after the latest corporate action date so the most recent price matches the current unadjusted market price.

## 4. Multi-Source Composition & Declarative Workarounds

Declarative configuration is defined as `serde`-serializable Rust structs with strict `deny_unknown_fields` validation and loaded from JSON (`series.json` and/or deterministic lexicographical merging of `*.json` fragments in a directory).

### 4.1 Source Bindings

Each track (`day`, `dividend`, `split`) declares a priority-ordered list of contributing sources projected from `MarketfeedCache` or declared inline, plus optional `validator.validate_sources` for cross-checking:

| Source Kind               | Supported Tracks           | Projection Rules                                                                                                                                      |
| ------------------------- | -------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| **`marketstack_eod`**     | `day`, `dividend`, `split` | Filters by `symbol` (and optional `exchange`); projects `close` (`day`), `dividend > 0` (`dividend`), and `split_factor != 1` (`split`) onto UTC date |
| **`coinmarketcap_quote`** | `day`                      | Filters by `symbol`, target `convert` currency, and optional `asset_id`; selects the latest quote snapshot per UTC calendar day                       |
| **`oxr`**                 | `day`                      | Reads `OxrRates` for `oxr_base` (default `"USD"`); computes `1 / rate(currency)` (or cross-rate `rate(target_base) / rate(currency)`) per UTC day     |
| **`xetra`**               | `day`                      | Reads imported `XetraEntry` records for `source_key`; projects `close` price onto entry date                                                          |
| **`investing`**           | `day`                      | Reads imported `InvestingEntry` records for `source_key`; projects `price` (close) onto entry date                                                    |
| **`manual`**              | `day`, `dividend`, `split` | Inline declarative `(date, value)` points authored in JSON for missing splits, dividends, or targeted price overrides                                 |

### 4.2 First-Wins Precedence & Per-Source Workarounds

Contributing `sources` are merged in declared priority order (**first-wins**: on any date where multiple sources provide an observation, the earliest-listed source wins and lower-priority sources fill missing dates). Coverage spans across contributing `day` sources are unioned into canonical disjoint spans. Each source carries explicit workarounds:

- **Date windowing (`earliest`, `latest`)**: Inclusive calendar-date bounds restricting which observations from the source participate in composition and validation.
- **Scaling (`scale: Option<f64>`)**: Multiplicative finite positive scale factor applied to source values (e.g., `0.01` to normalize sub-unit quotes such as pence to major currency units).
- **Exclusions (`exclude_dates`, `exclude_ranges`)**: Explicit dates or inclusive date ranges dropped from the source before merging (e.g., excluding known corrupt upstream spikes without mutating SQLite).
- **Pre-split-adjusted normalization (`split_adjusted: bool`, `day` track only)**: Declares that an input price source (such as a pre-split-adjusted CSV export) already has historical splits baked into its prices; `marketfeed-series` un-adjusts those prices forward using the symbol's composed `split` track onto the canonical unadjusted `day` baseline before merging, preventing double-adjustment when `SplitAdjusted` or `TotalReturn` mode is applied.
- **Reference validation sources (`validator.validate_sources`)**: Secondary sources compared against the composed track during validation without contributing points or coverage to the track.
- **Structured documentation (`note` / `reason`)**: Optional human- and agent-authored explanation fields on sources, exclusions, and manual entries that round-trip cleanly through JSON serialization.

## 5. FX Conversion & Resampling

- **Strict Exact-Date Series Conversion**: Converting a `DailySeries` from its symbol's `base` currency to a target currency `to` aligns observations strictly by exact calendar date using at most one multiply leg and one divide leg (identity when `from == to`, direct single-leg conversion to/from the root currency, or two-leg cross-conversion through a shared root currency). A converted observation is emitted only if the source price and every required FX rate exist on that exact date; coverage spans are intersected so `Gap` propagates over `NoTrading`. Disconnected, cyclic, or multi-hop currency graphs return a typed error.
- **Explicit Nearest-Date Point Lookups**: Point query helpers (`price_near`, `exchange_rate_near`) resolve a single `NaiveDate` in `O(log N)` time by returning the exact observation if available, falling back to the nearest earlier observation (or earliest available observation if querying prior to series start), and returning both the resolved value and its actual observation date so callers observe any carry-forward explicitly.
- **Calendar Resampling**: Pure resampling helpers downsample observations to `Day`, `Week` (Monday-anchored), `Month`, or `Year` granularity (configurable first- or last-observation per period) for concise inspection and CLI queries.

## 6. Pure Validation Analysis & Upstream Update Planning

### 6.1 Pure Validation Pass

`validate` executes deterministically and offline over the configured registry, cache reads (at an explicit `now` and optional `as_of`), and composed tracks via focused rule submodules, returning a wire-serializable `ValidationReport` containing typed `ValidationDiagnostic` records (`severity: Error | Warning | Info`, `symbol`, `track`, `message`, and structured `RuleDiagnostic` kind):

- **Configuration integrity**: Duplicate symbols/aliases, unresolved/cyclic/overly-deep `base` references, inverted date windows, invalid scales (`<= 0` or non-finite), or tracks with empty contributing source lists.
- **Value & structural sanity**: Non-finite values, non-positive prices or split ratios (`<= 0`), negative dividends, dividends greater than or equal to the unadjusted close price on the same date, and strict chronological ordering enforced by construction.
- **Freshness & coverage**: Per-track configurable `max_age` (`Days`, `Months`, `Years` evaluated against explicit `now`) and consecutive uncovered gap spans exceeding a configurable `max_gap_days` threshold.
- **Split-aware cliff / jump detection**: Single-day relative price moves exceeding a configurable threshold evaluated on `SplitAdjusted` prices so recorded splits do not trigger false alarms while unrecorded splits or bad ticks surface immediately.
- **Cross-source discrepancies**: Value mismatches across overlapping contributing sources and `validate_sources` beyond a configurable relative tolerance (`discrepancy_tolerance`), plus missing points reported by `validate_sources`.
- **Event frequency & metadata consistency**: Configurable minimum/maximum event counts per trailing window (e.g., dividend cadence checks) and upstream currency checks comparing provider `price_currency` metadata (when present) against the symbol's configured `base`.

### 6.2 Upstream Update Planning

To bridge declarative series definitions with `marketfeed-cache`'s explicit per-provider update methods without introducing network I/O into `marketfeed-series`, the crate provides a pure planning function (`CacheUpdatePlan`) that inspects all configured contributing and validation sources across all or selected symbols and emits deduplicated:

- Marketstack EOD symbols
- CoinMarketCap `(symbol, convert)` sets
- OpenExchangeRates base currencies

Callers (`marketfeed-cli` or downstream applications) consume this plan to drive `SqliteCache::update_*` calls explicitly.

## 7. Invariants

All changes to `marketfeed-series` must preserve the following invariants (in addition to all [workspace invariants](../../SPEC.md#4-workspace-invariants)):

1. **Read-Only Cache Boundary**: `marketfeed-series` accesses market data exclusively through the `MarketfeedCache` trait and never performs live network I/O, mutates SQLite, or writes derived files to disk.
2. **Finite Floating-Point Series Values**: All numeric values inside composed series (`day`, `dividend`, `split`, `adjustment`) and configuration transforms (`scale`, manual points) are finite `f64` values; `NaN` and `±∞` are rejected explicitly with typed errors.
3. **Strictly Ascending Unique Observations with Explicit Coverage**: Every `TimeSeries` and `DailySeries` enforces strictly ascending, duplicate-free dates by construction, and `DailySeries` preserves canonical disjoint cache coverage spans distinguishing `Present(f64)`, `NoTrading`, and `Gap`.
4. **Deterministic Bitemporal Views**: Evaluating series construction or validation with a given `(cache_state, config, as_of, now)` always produces byte-identical, deterministic results.
5. **Exact Three-Mode Adjustment Semantics**: `Raw`, `SplitAdjusted`, and `TotalReturn` modes compute backward-propagated cumulative factors anchored at `1.0` after the final corporate action, and `split_adjusted: true` inputs are normalized once onto the unadjusted baseline so splits are never double-applied.
6. **Strict Exact-Date FX Conversion on Series**: Series FX conversion aligns dates strictly without silent carry-forward across single-hop currency graphs, intersects coverage spans so `Gap` propagates over `NoTrading`, and fails fast on cyclic, disconnected, or multi-hop currency graphs.
7. **Schema-Validated Declarative JSON**: Configuration structs enforce `deny_unknown_fields`, preserve structured `note`/`reason` workaround annotations across serialization round-trips, and merge multi-file directories in deterministic sorted order.
8. **Pure, Wire-Serializable Diagnostics**: Validation emits structured `ValidationReport` data without logging side effects, network calls, or config mutations; all public series outputs, diagnostics, and update plans derive `Serialize` and `Deserialize`.
9. **Sync-First & Async-Ready Design**: No mandatory async runtime, no process-global state, and explicit injection of time (`now`, `as_of`) and cache backends.

## 8. Design Decisions

Crate-specific architectural choices and their rationales are documented in [`decisions/`](./decisions/):

- [0001 — Sparse Strictly-Sorted Series with Coverage Spans and Finite `f64` Math](./decisions/0001-sparse-sorted-series-and-finite-f64-math.md)
- [0002 — Declarative JSON Composition, Multi-File Merging, and Auditable Workarounds](./decisions/0002-declarative-json-composition-and-workarounds.md)
- [0003 — Three-Mode Price Adjustments and Strict Exact-Date FX Conversion](./decisions/0003-three-mode-adjustments-and-strict-fx-conversion.md)
- [0004 — Pure Validation Diagnostics and Read-Only Cache Update Planning](./decisions/0004-pure-validation-diagnostics-and-update-planning.md)
