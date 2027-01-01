# 0001. Multi-Crate Workspace Architecture and Layering

## Status

Accepted

## Context

`marketfeed` began as a single stateless crate providing typed Rust clients and CSV readers for financial market data sources. Expanding the project to cover demand-driven caching, quota throttling, complete historical fetch archives, composed time series, data-quality workarounds, and validation introduces stateful storage and domain-level modeling that conflict with the stateless, minimal-dependency guarantee of the core client crate.

At the same time, these layers share provider models, exact archival numeric types, lint policies, MSRV constraints, and release automation, and will evolve together in lockstep.

## Decision

Restructure the repository into a virtual Cargo workspace (`crates/*`) organized around six cohesive crates with strict acyclic dependencies (expanded from the original five-crate plan in [Decision 0005](./0005-shared-cache-server-and-client-architecture.md)):

1. **`marketfeed`** — Stateless, lossless provider clients, exchange CSV readers, pagination controls, and shared credential loading. Remains lightweight and free of storage or domain-normalization concerns.
2. **`marketfeed-cache`** — Persistent demand-driven caching, configurable rate/quota throttling, complete timestamped historical fetch records, generic historical data import APIs, backend-agnostic cache traits, and shared `serde` wire DTOs (with zero HTTP transport dependencies). Depends on `marketfeed`.
3. **`marketfeed-series`** — Time-series construction, multi-source composition (daily prices, dividends, splits, cumulative adjustments, FX conversions), declarative data-quality workarounds, and pure validation analysis. Depends on `marketfeed` and `marketfeed-cache`.
4. **`marketfeed-client`** — Synchronous HTTP client (`RemoteCache`) implementing `marketfeed-cache` traits (reads, batched reads, audit queries, and bearer-token authenticated imports/cache update triggers) for CLI and multi-machine Rust consumers targeting `marketfeed-server`. Depends on `marketfeed` and `marketfeed-cache`.
5. **`marketfeed-cli`** — Standalone CLI binary exposing subcommands for each layer—including a `validate` subcommand and optional remote server connectivity via `marketfeed-client`—with each layer gated behind Cargo features so callers can compile a lean CLI containing only the capabilities they need.
6. **`marketfeed-server`** — Standalone cache-only HTTP server binary owning a single SQLite archive as the concurrency boundary for multi-machine shared access, exposing read-only cache/batch/audit queries alongside bearer-token authenticated imports and cache update endpoints (optionally using `marketfeed-series` for `CacheUpdatePlan` execution). Depends on `marketfeed`, `marketfeed-cache`, and optionally `marketfeed-series`.

Workspace governance:

- **Per-crate and workspace documentation**: The repository root maintains a workspace-level `SPEC.md` and `decisions/` directory covering cross-crate architecture and invariants; each member crate maintains its own `SPEC.md` and `decisions/` directory.
- **Shared configuration & lockstep releases**: Rust edition, MSRV, license, repository metadata, and Clippy lints are declared in the root `Cargo.toml` and inherited by members. Published crates release in lockstep via automated release tooling (`release-please` with `cargo-workspace` and `linked-versions`).
- **Consumer-agnostic scope**: All crates remain strictly focused on objective market data and never couple to downstream portfolio-management or user-state concepts.

## Consequences

- **Positive**: Consumers needing only stateless API clients or CSV parsers continue depending solely on `marketfeed` with zero storage or series overhead.
- **Positive**: Compile-time crate boundaries enforce clean layering and prevent storage or normalization concerns from leaking into raw provider clients.
- **Positive**: Feature-gated `marketfeed-cli` and `marketfeed-server` support both lean single-layer binaries and full-featured operator/agent/multi-machine deployments from consistent interfaces.
- **Positive**: Lockstep versioning simplifies cross-crate compatibility and release management.
- **Trade-off**: Coordinating multiple crates adds workspace manifest, CI, and release-configuration overhead compared to a single crate.
