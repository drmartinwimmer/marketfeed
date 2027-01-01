# 0001. Synchronous HTTP Remote Cache Client over Shared `marketfeed-cache` Wire DTOs

## Status

Accepted

## Context

Multi-machine Rust consumers (`marketfeed-cli` and downstream applications built on `marketfeed-series`) need to read cached observations, run multi-symbol validation without N+1 network round-trips, inspect bitemporal audit histories, ingest one-off historical imports, and trigger cache updates against a shared `marketfeed-server` instance.

Workspace [Decision 0003](../../../decisions/0003-synchronous-first-with-async-ready-boundaries.md) keeps core library crates synchronous and free of mandatory async runtimes, while [Decision 0005](../../../decisions/0005-shared-cache-server-and-client-architecture.md) places shared pure-`serde` wire DTOs in `marketfeed-cache` and isolates HTTP client transport inside `marketfeed-client`.

## Decision

Implement `RemoteCache` inside `marketfeed-client` using `reqwest::blocking` with `rustls-tls`:

- **Trait parity with `SqliteCache`**: Implement `MarketfeedCache` (including overriding `batch_query` to issue a single `POST /v1/cache/batch`), `MarketfeedCacheAudit`, and `MarketfeedCacheImport` directly on `RemoteCache`.
- **Typed write-endpoint authentication**: Separate read-only requests (`AuthMode::PublicRead`) from mutating requests (`AuthMode::BearerWrite`) internally so bearer tokens are only transmitted on import and update endpoints, while read-only clients need no token configuration.
- **Declarative `client.json` and shared `secrets.json` loading without ambient env vars**:
  - `RemoteCacheConfig` (annotated with `api_manifest::ConfigFile` for `client.json`) holds non-secret client settings (`base_url`, `timeout_seconds`) with default OS config path resolution (`<config_dir>/marketfeed/client.json`).
  - `ClientSecrets` (annotated with `api_manifest::ConfigFile` for `secrets.json`) mirrors `marketfeed::secrets::MarketfeedSecrets` (`from_default_path()`, `from_search_path()`, `from_path()`), deserializing only `server_write_token` with `#[serde(default)]` so provider API keys and server write tokens can safely share one `secrets.json` file without muddling crate boundaries. Explicit inline and `--write-token-file` overrides remain supported.

## Consequences

- **Positive**: `SeriesEngine<RemoteCache>` and `marketfeed-cli` work seamlessly against `marketfeed-server` with zero async runtime requirement and single-request batch prefetching during `validate`.
- **Positive**: Reusing `marketfeed_cache::protocol` DTOs guarantees compile-time wire alignment with `marketfeed-server` without coupling server and client crates.
- **Trade-off**: Callers inside an async runtime must invoke `RemoteCache` on a blocking thread pool (consistent with Workspace Decision 0003).
