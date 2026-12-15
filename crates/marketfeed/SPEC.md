# `marketfeed` Specification

`marketfeed` is the core stateless, typed Rust client library and optional companion CLI binary in the [`marketfeed` workspace](../../SPEC.md) for querying online financial market and currency APIs and parsing exchange CSV exports.

## 1. Goals

- **Stateless, Composable Data Access**: Provide focused, reusable interfaces to external market data backends without coupling to any downstream application's storage, caching, or domain model.
- **Lossless Typed Representations**: Deserialize backend responses and CSV exports directly into strongly typed Rust structs using exact decimal numbers (`Decimal`) and typed calendar/UTC timestamps, preserving all source fields and nullable values without lossy conversion or silent record filtering.
- **Transparent, Bounded Pagination**: Hide offset/page iteration loops behind a declarative pagination limit model so callers receive a unified collection while preventing runaway requests.
- **Shared, Predictable Credential Loading**: Offer a standard file-based secrets loader usable by both the `marketfeed` CLI and downstream binaries built on the library, without implicit environment-variable coupling.
- **Clean Library / CLI Separation**: Keep the library lightweight and free of CLI argument-parsing dependencies while offering an opt-in CLI binary that exposes each provider as a subcommand outputting JSON to `stdout`.
- **Reliability & Strict Code Hygiene**: Avoid panics in production paths, surface all validation, transport, parsing, and server errors explicitly via structured provider-specific error types, and pass all automated formatting, linting, audit, and test checks.

## 2. Non-Goals & Architectural Boundaries

`marketfeed` intentionally excludes downstream application concerns:

- **No Persistence or Caching**: Local databases, file caches, and HTTP response caches belong in downstream consumers.
- **No Incremental Sync State**: Tracking watermarks, last-fetched dates, or update schedules is outside scope.
- **No Domain Transformation or Normalization**: Cross-provider unification, symbol mapping, currency conversion, split/dividend series adjustment, and filtering out incomplete records belong in downstream consumers.
- **No Synthetic Record Enrichment**: Parsed records represent the source payload faithfully and do not require caller-injected domain metadata (such as injecting a symbol into a CSV row that does not contain one).

## 3. Data Sources

`marketfeed` supports two categories of data sources:

| Category    | Source                | Capabilities                                                                 |
| ----------- | --------------------- | ---------------------------------------------------------------------------- |
| Online REST | **Marketstack**       | End-of-day (EOD) equity and ETF records with transparent multi-page fetching |
| Online REST | **CoinMarketCap**     | Latest multi-currency cryptocurrency quotes with full asset metadata         |
| Online REST | **OpenExchangeRates** | Latest and historical currency exchange rates with optional filtering        |
| Offline CSV | **Xetra / Börse**     | Deutsche Börse / Xetra historical exports (semicolon-delimited, preamble)    |
| Offline CSV | **Investing.com**     | Investing.com historical exports (`K`/`M`/`B` volume suffixes, `-` nulls)    |

## 4. Invariants

All changes to `marketfeed` must preserve the following invariants:

1. **Statelessness**: Library calls perform no hidden persistence, background threads, or implicit I/O beyond the operation explicitly requested by the caller (HTTP requests, reading a supplied stream/path, or explicitly loading a secrets file).
2. **Exact Numeric & Structural Fidelity**: Prices, exchange rates, volumes, and percentages are never converted to binary floating-point types (`f32`/`f64`). Nullable or missing source values are modeled explicitly with `Option` and never cause records to be silently dropped.
3. **Chronological Total Ordering**: Time-series entry and quote snapshot types (`MarketstackEodEntry`, `CoinmarketcapAssetQuote`, `OxrRates`, `XetraEntry`, `InvestingEntry`) maintain a total order (`Ord`) anchored on their primary date or timestamp, and use `BTreeMap` for key-value maps so downstream consumers can sort, deduplicate, and serialize deterministically.
4. **Fail-Fast Validation & Structured Errors**: Empty or whitespace-only API credentials, missing required query inputs (such as empty symbol lists), out-of-range page limits, and malformed CSV rows return explicit, typed errors. Structured API error payloads from online providers are decoded and surfaced regardless of HTTP status code.
5. **Bounded Pagination**: Multi-page endpoints never loop unboundedly. Iteration terminates when a page returns zero items, when all reported items have been retrieved, or when the requested page count or configured safety ceiling is reached.
6. **Optional CLI & Lazy Credentials**: The core library compiles without CLI dependencies (`clap` is gated behind the `cli` feature) and never prints to standard output. In the CLI binary, credentials are loaded lazily only for online subcommands; offline CSV subcommands execute without accessing secrets files.
7. **Secrets Resolution Semantics**: Explicit secrets file paths fail if missing, unreadable, or invalid JSON. Directory-based resolution checks an application-specific configuration directory before falling back to the default `marketfeed` configuration directory; an absent file yields empty credentials, while any existing unreadable or malformed file fails explicitly.
8. **Synchronous Pure-Rust Transport**: Online clients use synchronous blocking HTTP with pure-Rust TLS (`rustls`), avoiding mandatory async runtime or system OpenSSL dependencies.
9. **Zero-Panic Production Code & Quality Gates**: Production code avoids panicking operations and silent error suppression, keeps the dependency footprint minimal, and satisfies all repository verification checks (formatting, Clippy, Purist, tests, security audit, MSRV consistency, and Nix builds).

## 5. Design Decisions

Major architectural choices and their rationales are documented in [`decisions/`](./decisions/):

- [0001 — Stateless, Lossless Data-Source Boundary](./decisions/0001-stateless-lossless-data-source-boundary.md)
- [0002 — Synchronous Blocking HTTP with Pure-Rust TLS](./decisions/0002-synchronous-blocking-http-with-rustls.md)
- [0003 — Transparent, Bounded Pagination](./decisions/0003-transparent-bounded-pagination.md)
- [0004 — Optional CLI Feature and Binary Isolation](./decisions/0004-optional-cli-feature-and-binary-isolation.md)
- [0005 — Shared File-Based Secrets with Fallback and Lazy CLI Loading](./decisions/0005-shared-file-based-secrets-with-fallback.md)
- [0006 — Chronological Total Ordering on Time-Series Entries](./decisions/0006-chronological-total-ordering-on-time-series-entries.md)
