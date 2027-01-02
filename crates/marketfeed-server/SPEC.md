# `marketfeed-server` Specification

`marketfeed-server` is the standalone cache-only HTTP server crate and binary (`marketfeed-server`) in the [`marketfeed` workspace](../../SPEC.md), acting as the single SQLite concurrency and access-control boundary for shared multi-machine and multi-user deployments.

## 1. Goals

- **Single-Owner SQLite Concurrency Boundary**: Own `cache.sqlite` exclusively inside one server process and serialize database access cleanly behind an explicit blocking boundary, preventing multi-user WAL permission hazards and cross-process `SQLITE_BUSY` contention.
- **Complete `v1` Cache Wire Protocol**: Implement every endpoint defined in `marketfeed_cache::protocol::ProtocolRoutes`—health check, single-key queries, multi-provider batched queries (`POST /v1/cache/batch`), fetch and observation-history audit queries, idempotent historical imports, and authenticated upstream cache updates.
- **Fail-Closed Read/Write Auth Separation**: Serve read-only cache, batch, and audit endpoints without authentication by default (relying on deployment-level network isolation), while protecting all mutating endpoints (`import` and `update`) with constant-time bearer-token verification (`Authorization: Bearer <token>`). When no write token is configured, write endpoints fail closed (`403 Forbidden`).
- **Scheduler-Agnostic Request-Driven Updates**: Execute upstream cache updates explicitly on authenticated `POST /v1/update/*` requests using the server's configured `secrets.json` and `cache.json` policies, enabling external schedulers (such as `systemd` timers or `cron`) and authorized remote callers to trigger updates without embedding a scheduler daemon.
- **Lightweight Pure-Rust Stack**: Build on `axum`, `tokio`, `tracing`, and `subtle`—reusing the workspace's existing `hyper`/`tower`/`tracing` transitive stack while keeping route definitions declarative, observable via structured logs (`RUST_LOG`), gracefully stoppable on `SIGINT`/`SIGTERM`, and statically discoverable by `api-manifest` without coupling to `marketfeed-client`.

## 2. Non-Goals & Architectural Boundaries

- **No Time-Series Composition or Validation Endpoints**: Series composition, FX conversion, adjustments, and validation remain client-side in `marketfeed-series` so Rust applications and agents can evaluate any local `series.json` revision against the shared cache.
- **No Built-In Cron Scheduler**: Periodic scheduling and alerting belong to external host orchestration (e.g., `systemd` timers or `cron`).
- **No TLS Termination or Multi-Tenant RBAC**: Transport encryption and network-level access control are delegated to the deployment environment (private network, reverse proxy, or mesh VPN).
- **No Dependency on `marketfeed-client`**: `marketfeed-server` shares wire DTOs exclusively via `marketfeed-cache`.

## 3. Invariants

All changes to `marketfeed-server` must preserve the following invariants (in addition to all [workspace invariants](../../SPEC.md#4-workspace-invariants)):

1. **Fail-Closed Writes**: If no write bearer token is configured, every `import` and `update` route returns `403 Forbidden`; invalid or missing tokens return `401 Unauthorized` using constant-time byte comparison.
2. **Strict Request Size Bounding**: Incoming HTTP request bodies are bounded by `max_body_bytes` before JSON deserialization.
3. **Structured JSON Error Responses**: Every non-2xx response returns a valid `ServerErrorResponse` JSON payload with an appropriate HTTP status code and `ServerErrorCode`.
4. **Blocking I/O Isolation**: SQLite operations and synchronous upstream HTTP provider calls run on Tokio's blocking thread pool (`spawn_blocking`), never stalling async network worker threads.

## 4. Design Decisions

- [0001 — Cache-Only HTTP Server, Fail-Closed Write Auth, and Axum Runtime](./decisions/0001-cache-only-http-server-and-auth-boundary.md)
