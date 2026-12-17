# 0001. Stateless, Lossless Data-Source Boundary

## Status

Accepted

## Context

`marketfeed` provides a reusable interface to external financial market APIs and exchange CSV exports. Different downstream consumers have incompatible requirements for persistence (files vs. databases), incremental sync state, symbol mapping, base currencies, and handling of incomplete or untracked records.

Performing opinionated transformations inside a client library—such as converting prices to binary floats, flattening multi-currency quote maps to a single currency while dropping null-priced entries, or requiring caller-supplied ticker symbols on CSV rows—would lose precision or force application-specific assumptions onto every consumer.

## Decision

Keep `marketfeed` strictly stateless and return untransformed, strongly typed provider models:

- **No persistence, caching, or sync state**: Local storage, caches, incremental updaters, and symbol tables remain outside `marketfeed`.
- **Exact decimal arithmetic**: Represent monetary amounts, exchange rates, volumes, and percentages with `rust_decimal::Decimal` (or integer unit counts where exact, such as Xetra volumes), never binary floating-point types.
- **Preserve full source fidelity**: Retain provider structures such as CoinMarketCap's multi-currency `quote` map, optional/nullable OHLCV fields on Marketstack EOD records, and `-`/empty missing-value sentinels as `Option` rather than silently filtering out records or flattening payloads.
- **No synthetic domain fields**: CSV readers parse only what is present in the source file and do not require caller-injected metadata or apply opinionated sorting side effects.

## Consequences

- **Positive**: Any downstream consumer can build its own storage, filtering, currency conversion, and normalization layer without precision loss or hidden data drops.
- **Positive**: Serialization round-trips (including JSON CLI output) remain faithful to upstream provider schemas.
- **Trade-off**: Downstream applications must maintain a thin adapter layer to map provider-specific types into their internal domain models.
