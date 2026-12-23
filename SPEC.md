# `marketfeed` Workspace Specification

`marketfeed` is a multi-crate Rust workspace for querying, caching, archiving, composing, and validating objective financial market and currency data.

## 1. Goals

- **Layered, Composable Architecture**: Organize market-data concerns into focused workspace crates with clear dependency boundaries so downstream consumers adopt only the layers they need—from raw stateless provider clients up to cached historical storage, composed time series, and CLI tooling.
- **Consumer-Agnostic Market Data**: Model objective public market and foreign-exchange data independently of any downstream application's domain model.
- **Quota-Safe, Demand-Driven Access**: Support configurable rate limiting, persistent quota budgets, and range-aware caching so consumers reuse previously fetched data without exceeding upstream provider limits.
- **Complete, Bitemporal Historical Fidelity**: Retain complete provider payloads alongside fetch timestamps so historical state can be audited, investigated, and reconstructed point-in-time (`as-of`), while default time-series views naturally surface the most recent complete data and fill gaps across historical fetches.
- **Composable Time Series & Transparent Workarounds**: Construct normalized multi-track time series (daily prices, dividends, splits, derived adjustments, and FX conversions) across heterogeneous sources with declarative, auditable workarounds for upstream data-quality issues.
- **Pure Validation for Human & Agent Remediation**: Expose deterministic, side-effect-free validation diagnostics through library APIs and a feature-gated CLI subcommand so operators or AI agents can investigate anomalies and configure declarative workarounds.
- **Sync-First, Async-Ready Design**: Keep library APIs synchronous and lightweight today while maintaining clean separation between pure domain logic and I/O so future async runtimes or daemon services can build on top without redesign.
- **Strict Quality & Hygiene**: Enforce uniform formatting, workspace Clippy lints, Purist AST rules, MSRV compatibility, security audits, and reproducible Nix builds across every crate.

## 2. Non-Goals & Architectural Boundaries

The `marketfeed` workspace intentionally excludes application-specific user state:

- **No Portfolio or User-State Management**: Accounts, positions, transactions, tax calculations, trading strategies, and portfolio valuations belong strictly in downstream consumers.
- **No Consumer-Specific Migration Coupling**: Pre-existing historical datasets are ingested through generic, provider-typed import interfaces rather than embedding any consumer's proprietary storage schema inside `marketfeed` crates.
- **No Opaque Auto-Healing on Ingestion**: Upstream anomalies are preserved faithfully in historical records and addressed through explicit, declarative workarounds rather than silent mutation during fetch.
- **No Mandatory Async Runtime**: Core crates do not require `tokio` or any other async runtime.

## 3. Workspace Crate Architecture

The workspace is structured as a virtual Cargo workspace with member crates under `crates/`. Crates follow a strict acyclic dependency hierarchy:

```text
                                                             ┌──  marketfeed-cli
                                                             │    (feature-gated CLI
marketfeed  <──  marketfeed-cache  <──  marketfeed-series  <─┤     & validate subcommand)
(stateless)      (SQLite, history,      (time series,        │
                  cache, throttle)       workarounds,        └──  marketfeed-server
                                         validation)              (feature-gated HTTP
                                                                   server for shared
                                                                   multi-machine access)
```

| Crate                   | Status    | Responsibility                                                                                                                                                                                                                                                                                   | Spec                                                                     |
| ----------------------- | --------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------ |
| **`marketfeed`**        | Active    | Stateless, lossless REST API clients and exchange CSV readers returning exact-decimal typed provider models, pagination controls, and shared credential loading.                                                                                                                                 | [`crates/marketfeed/SPEC.md`](./crates/marketfeed/SPEC.md)               |
| **`marketfeed-cache`**  | Active    | SQLite-backed persistence layer providing complete timestamped historical fetch records (bitemporal and audit-grade retention), range-aware caching, persistent configurable throttling/quota budgets, and generic historical import APIs.                                                       | [`crates/marketfeed-cache/SPEC.md`](./crates/marketfeed-cache/SPEC.md)   |
| **`marketfeed-series`** | Specified | Normalized time-series construction over stored/imported source data (dense daily prices, dividends, splits, three-mode adjustments, strict exact-date FX conversion), declarative JSON multi-source composition and workarounds, read-only cache update planning, and pure validation analysis. | [`crates/marketfeed-series/SPEC.md`](./crates/marketfeed-series/SPEC.md) |
| **`marketfeed-cli`**    | Specified | Standalone `marketfeed` CLI binary with feature-gated layers (raw sources, cache management, series queries, and top-level `validate` subcommand) allowing lean builds tailored to the caller's needs.                                                                                           | [`crates/marketfeed-cli/SPEC.md`](./crates/marketfeed-cli/SPEC.md)       |
| **`marketfeed-server`** | Planned   | Standalone HTTP server binary with feature-gated layers exposing `marketfeed-cache` (and optionally `marketfeed-series`) for multi-machine shared caching, centralized provider credentials, and global quota/fetch coordination.                                                                | _Added with crate_                                                       |

Each crate maintains its own `SPEC.md` and `decisions/` directory covering crate-specific invariants and design choices, while inheriting the workspace-wide invariants below.

## 4. Workspace Invariants

All crates in the workspace must uphold the following invariants:

1. **Strict Layering & Stateless Core**: `marketfeed` remains strictly stateless and free of database, caching, throttling, or domain-normalization dependencies. Higher layers depend downward only.
2. **Layered Numeric Fidelity**: `marketfeed` and `marketfeed-cache` preserve exact numeric representations (`Decimal` or exact integers) losslessly for transport, archival storage, and auditability; `marketfeed-series` projects stored observations into validated finite floating-point (`f64`, rejecting `NaN` and `±∞`) for multiplication- and division-heavy analytical time-series math (adjustments, scaling, FX conversions, and relative anomaly checks).
3. **Complete Historical Retention & Bitemporal Reproducibility**: Persistent fetch records preserve full typed provider payloads (including fields not immediately projected into time series) alongside fetch timestamps so historical states remain auditable and reconstructable `as-of` a past point in time.
4. **Separation of Operational Data and Declarative Configuration**: Machine-managed operational and historical state (cached entries, raw fetch records, persistent quota ledgers) lives in SQLite, while human- and agent-authored policies (throttling rules, series composition specs, data-quality workarounds) are expressed in declarative, version-controllable files.
5. **Pure Domain Logic Decoupled from I/O**: Parsing, series composition, adjustment math, FX conversion, and validation are pure, deterministic operations free of hidden network/filesystem I/O, global mutable state, or thread-local assumptions—preserving a clean path to future async or service wrappers.
6. **Feature-Gated Binary Lean Builds**: Both `marketfeed-cli` and `marketfeed-server` modularize capabilities behind Cargo features per workspace layer so minimal builds do not pull in unused storage or series dependencies.
7. **Lockstep Workspace Versioning**: All published crates in the workspace share a synchronized version managed via automated release tooling (`release-please`), with unified MSRV, Rust edition, and Clippy lints inherited from the workspace manifest.
8. **Zero-Panic Production Code & Uniform Verification**: Every crate avoids panicking production paths, surfaces typed errors explicitly, keeps dependencies lightweight, and passes all workspace verification gates (`cargo fmt`, `cargo clippy`, `cargo test`, `purist`, `cargo audit`, `taplo`, `prettier`, MSRV check, and Nix flake checks).

## 5. Workspace Design Decisions

Workspace-wide architectural decisions are recorded in [`decisions/`](./decisions/):

- [0001 — Multi-Crate Workspace Architecture and Layering](./decisions/0001-multi-crate-workspace-architecture.md)
- [0002 — SQLite Bitemporal Historical Storage and Declarative Configuration](./decisions/0002-sqlite-bitemporal-history-and-declarative-config.md)
- [0003 — Synchronous-First APIs with Async-Ready Boundaries](./decisions/0003-synchronous-first-with-async-ready-boundaries.md)
- [0004 — Pure Validation Analysis and Agent-Assisted Declarative Workarounds](./decisions/0004-pure-validation-and-agent-assisted-workarounds.md)
