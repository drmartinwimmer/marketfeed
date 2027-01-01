# `marketfeed-client` Specification

`marketfeed-client` is the synchronous HTTP client crate in the [`marketfeed` workspace](../../SPEC.md) enabling `marketfeed-cli` and downstream Rust applications to access a shared `marketfeed-server` cache over HTTP(S).

## 1. Goals

- **Drop-In Remote Cache Backend**: Provide `RemoteCache` implementing `marketfeed-cache`'s `MarketfeedCache`, `MarketfeedCacheAudit`, and `MarketfeedCacheImport` traits so callers can switch between embedded `SqliteCache` and a shared `marketfeed-server` without rewriting domain logic.
- **Single-Round-Trip Batch Reads**: Override `MarketfeedCache::batch_query` to hit `POST /v1/cache/batch` in one HTTP request so multi-symbol operations (such as `marketfeed-series` validation) avoid N+1 network latency.
- **Explicit Authenticated Cache Updates**: Expose typed methods for triggering server-side cache updates (`update_marketstack_recent`, `update_marketstack_history`, `update_coinmarketcap`, `update_oxr_latest`, `update_oxr_historical`) and checking server health (`GET /v1/health`).
- **Predictable Config & Shared Secrets Loading**: Load declarative client settings from `client.json` (`RemoteCacheConfig`) and optional write tokens (`server_write_token`) from the shared `secrets.json` convention (`ClientSecrets::from_default_path()` / `from_search_path()` / `from_path()`), matching `marketfeed::secrets::MarketfeedSecrets` without coupling provider keys and server write tokens across crate boundaries.
- **Least-Privilege Split Auth**: Send read-only queries and audit requests without credentials; attach `Authorization: Bearer <token>` only on write endpoints (imports and cache updates), failing fast if a configured write token or explicit file is unreadable or empty.
- **Compile-Time Wire Alignment**: Reuse the pure `serde` DTOs and route constants defined in `marketfeed_cache::protocol` so client and server contracts stay synchronized without duplicating structs.
- **Synchronous Pure-Rust Transport**: Build on `reqwest::blocking` with `rustls-tls`, preserving the workspace's sync-first, zero-mandatory-async-runtime ergonomics.

## 2. Non-Goals & Architectural Boundaries

- **No Local SQLite Persistence**: Local caching and offline snapshots belong outside `marketfeed-client`.
- **No Series Computation or Validation**: Time-series composition, FX conversion, and validation live in `marketfeed-series` (which consumes `RemoteCache` via `MarketfeedCache`).
- **No HTTP Server Implementation**: Serving requests and owning `cache.sqlite` belong in `marketfeed-server`.
- **No Implicit Environment-Variable Discovery**: Configuration and secrets are loaded via explicit paths or standard OS config directories (`<config_dir>/marketfeed/{client.json,secrets.json}`) with no hidden environment-variable coupling.

## 3. Invariants

All changes to `marketfeed-client` must preserve the following invariants (in addition to all [workspace invariants](../../SPEC.md#4-workspace-invariants)):

1. **Strict Scheme & Token Validation**: Base URLs must use `http` or `https` with a host; empty or whitespace-only write tokens fail fast with typed errors rather than sending malformed `Authorization` headers.
2. **Never Leak Write Tokens on Read Requests**: `Authorization` headers are attached strictly to write endpoints (`import` and `update`) and never sent on `health`, `query`, `batch`, or `audit` requests.
3. **Structured Error Mapping**: Non-2xx server responses decode `ServerErrorResponse` when present and preserve HTTP status codes and authorization failures (`401`/`403`) cleanly into `ClientError` and `CacheError`.
4. **Synchronous Pure-Rust HTTP**: Uses `reqwest::blocking` with `rustls-tls` and explicit request timeouts without introducing mandatory async runtimes or global mutable state.

## 4. Design Decisions

- [0001 — Synchronous HTTP Remote Cache Client over Shared `marketfeed-cache` Wire DTOs](./decisions/0001-sync-http-remote-cache-client.md)
