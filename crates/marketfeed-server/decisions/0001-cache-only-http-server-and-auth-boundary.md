# 0001. Cache-Only HTTP Server, Fail-Closed Write Auth, and Axum Runtime

## Status

Accepted

## Context

Shared multi-machine and multi-user deployments require a single process owning `cache.sqlite` to serve read-only cache/batch/audit queries and authenticated imports and cache updates ([Workspace Decision 0005](../../../decisions/0005-shared-cache-server-and-client-architecture.md)).

Because the workspace already pulls `tokio`, `hyper`, `hyper-util`, `tower`, `http`, `http-body-util`, `bytes`, and `subtle` transitively (via `reqwest` and `rustls`), adding minimal `axum` introduces only a tiny incremental dependency footprint (`axum`, `axum-core`, `matchit`) while dramatically reducing HTTP plumbing complexity and enabling automatic HTTP endpoint tracking in `api-manifest`.

## Decision

Implement `marketfeed-server` on `axum` (default features) with `tracing` request logging, `SIGINT`/`SIGTERM` graceful shutdown, and fail-closed write authentication:

- **Declarative `axum::Router` with split read/write layers**:
  - Group read-only endpoints (`GET /v1/health`, `/v1/cache/*`, `/v1/audit/*`) and write endpoints (`/v1/import/*`, `/v1/update/*`) into separate routers merged together, applying `middleware::from_fn_with_state` write authentication strictly to the write router and `DefaultBodyLimit::max(max_body_bytes)` across all routes.
  - Use a thin `ApiJson<T>` extractor and `ApiError` (`impl IntoResponse`) so malformed JSON, oversized bodies, unknown routes, and storage/upstream errors all return structured `ServerErrorResponse` JSON payloads.
  - Offload all `SqliteCache` access and synchronous upstream provider calls (`MarketstackClient`, `CoinmarketcapClient`, `OxrClient`) onto `tokio::task::spawn_blocking` guarded by a single `Arc<Mutex<SqliteCache>>`, ensuring serialized SQLite writes and zero blocking of async network threads.
- **Fail-closed bearer-token write protection**:
  - Load `server_write_token` via `ServerSecrets` (`#[derive(ConfigFile)]`, `secrets.json`) or explicit `--write-token-file` override; verify `Authorization: Bearer <token>` with constant-time byte comparison (`subtle::ConstantTimeEq`).
  - When no write token is configured, mutating routes fail closed with `403 Forbidden` (and `GET /v1/health` reports `writes_enabled: false`) so a misconfigured server never exposes unauthenticated writes.
- **Dual library + binary crate layout**:
  - Expose `CacheServer`, `BoundServer`, `ServerConfig`, `ServerSecrets`, `ServerError`, and `MarketfeedServerCli` from `src/lib.rs` so integration tests and Rust callers can bind ephemeral loopback servers cleanly, while `src/main.rs` provides the `marketfeed-server` CLI binary.

## Consequences

- **Positive**: Declarative routing, typed JSON extraction, middleware-enforced auth separation, and `axum::serve(...).with_graceful_shutdown(...)` keep server code concise and easy to read.
- **Positive**: `api-manifest` natively extracts all Axum routes into `crates/marketfeed-server/API.md` for automated HTTP API drift detection.
- **Positive**: Misconfigured deployments without a write token safely default to read-only operation, and `marketfeed-server` has zero compile-time dependency on `marketfeed-client` (using it only as a `dev-dependency` for end-to-end integration tests).
- **Trade-off**: Adds `axum`, `axum-core`, and `matchit` to `Cargo.lock` compared to raw `hyper`, and requires literal route strings in `Router::route` for static `api-manifest` discovery (guarded by unit tests verifying parity with `ProtocolRoutes`).
