# 0005. Shared Cache Server, `marketfeed-client`, and Multi-Machine Access

## Status

Accepted

## Context

Deployments spanning multiple machines or OS users on a private network (such as a LAN, VLAN, VPN, or mesh network) need to support five coordinated workflows simultaneously:

1. **Periodic and on-demand cache updates**: Refreshing upstream market data in the shared cache via scheduled jobs or ad-hoc triggers.
2. **Multi-machine CLI queries**: Running `marketfeed` CLI queries and audits from multiple machines against the shared archive.
3. **Multi-machine Rust applications**: Running downstream Rust applications built on `marketfeed-series` and `marketfeed-cache` across multiple machines.
4. **Isolated validation agents**: Running an AI agent under a different OS user or machine to validate `marketfeed-series` diagnostics and iteratively test proposed declarative workaround edits in a local Git checkout of `series.json` before committing or deploying them.
5. **One-off historical imports**: Running ad-hoc CSV or historical dataset imports from a different OS user or machine than the updater or validation agent.

Two fundamental architectural questions arise for this deployment model:

- **Concurrency boundary (SQLite behind a server vs. PostgreSQL)**:
  - Sharing a SQLite file directly across different OS users (even on the same host) is fragile because SQLite WAL mode requires write access to the directory and `-wal`/`-shm` sidecar files even for readers, and SQLite cannot safely be shared over network filesystems.
  - Replacing SQLite with PostgreSQL would provide native multi-user/multi-machine MVCC and database roles, but would either eliminate standalone zero-infrastructure SQLite usage or force `marketfeed-cache` to maintain dual SQL dialects, migrations, and test matrices, while coupling every client binary to the internal database schema and adding ongoing database administration and major-version upgrade overhead.
- **Server scope & client/protocol packaging**:
  - Downstream applications are Rust binaries linking `marketfeed-series` directly, and `series.json` is version-controlled in Git so local machines and validation agents must be able to evaluate un-deployed local `series.json` revisions against the shared cache.
  - Exposing composed `marketfeed-series` queries over REST on the server would add redundant API surface without solving local workaround validation.
  - Conversely, performing multi-symbol operations (such as `marketfeed validate`) via sequential single-symbol HTTP requests would incur N+1 network round-trip latency unless batch reads are supported.

## Decision

Keep embedded SQLite as the sole storage engine and establish **`marketfeed-server` + `marketfeed-client`** as the single concurrency, access-control, and network boundary for shared deployments:

- **SQLite behind `marketfeed-server` as the sole concurrency boundary**:
  - Standalone local deployments continue using `SqliteCache` directly with zero external infrastructure.
  - In shared deployments, `marketfeed-server` runs as a dedicated service (single OS user) and is the **only process opening `cache.sqlite`**. All local and remote consumers—including periodic update jobs, remote CLI invocations, downstream Rust applications, validation agents, and one-off import jobs—communicate through `marketfeed-server` rather than sharing the SQLite file across processes or users.
- **Cache-only server scope & client-side `marketfeed-series`**:
  - `marketfeed-server` exposes the **cache boundary**: single-key reads, **batched multi-key reads** (eliminating N+1 network latency for `validate` and multi-symbol apps), audit queries (`fetches` and observation history), idempotent generic imports, and authenticated cache update endpoints.
  - `marketfeed-series` remains strictly client-side for series construction, FX conversion, adjustments, and validation, allowing Rust applications and validation agents to evaluate any local Git revision of `series.json` against the shared remote cache.
  - `marketfeed-server` depends on `marketfeed-series` only when executing config-driven update plans (`CacheUpdatePlan`), not to serve composed time-series endpoints.
- **Request-driven cache updates over HTTP**:
  - Cache updates are triggered explicitly through `marketfeed-server`'s authenticated update endpoints (e.g., via `marketfeed cache update --server ...` or `marketfeed series update --server ...`), using the server's configured upstream provider credentials and throttling policies.
  - Keeping `marketfeed-server` request-driven rather than embedding an internal scheduler lets operators run periodic refreshes with whatever scheduling and observability tooling fits their environment (for example, `systemd` timers or `cron`), as well as trigger ad-hoc updates remotely when authorized, while serializing all SQLite writes cleanly inside the server process.
- **Read/write access separation**:
  - **Read-only endpoints** (cache queries, batch reads, audit queries) are unauthenticated by default, relying on deployment-level network isolation (such as a private LAN, VLAN, VPN, or mesh network).
  - **Write endpoints** (idempotent imports and upstream cache update endpoints) require bearer-token authentication (`Authorization: Bearer <token>`), provisioned only for authorized machines or users.
  - Read-only validation agents and downstream applications never receive write tokens or upstream provider API secrets (`secrets.json`), enforcing least privilege at the HTTP boundary.
- **Dedicated `marketfeed-client` crate with shared `serde` wire DTOs in `marketfeed-cache`**:
  - Expand `marketfeed-cache`'s backend-agnostic seam beyond single-key reads to include batched reads, audit queries, and idempotent imports, and host the pure `serde` wire request/response DTOs in `marketfeed-cache` alongside its existing wire-serializable models (`CacheResult`, `ImportReport`, `UpdateReport`, etc.)—requiring zero HTTP client or server dependencies inside `marketfeed-cache`.
  - Introduce `marketfeed-client` (depending on `marketfeed` and `marketfeed-cache`) to provide the synchronous `RemoteCache` HTTP client (built on `reqwest::blocking` with `rustls-tls`) implementing `marketfeed-cache` traits plus authenticated cache update triggers for `marketfeed-cli` and downstream Rust applications.
  - Because both `marketfeed-client` and `marketfeed-server` depend independently on `marketfeed-cache` for shared wire DTOs, client/server protocol alignment is enforced at compile time without introducing a separate protocol-only crate and without `marketfeed-server` depending on `marketfeed-client`.
- **Planned optional future expansions** (explicitly deferred from initial scope, preserved by the architecture):
  - **Read-only `series.json` serving**: Optionally allow `marketfeed-server` to serve its deployed `series.json` read-only as a convenience default for remote CLI/apps when no local `--series-config` path is provided.
  - **Consistent SQLite snapshot export**: Optionally expose a read-only SQLite snapshot endpoint (using SQLite's online backup / `VACUUM INTO`) so mobile or disconnected machines can pull a consistent local `cache.sqlite` copy for offline usage.

## Consequences

- **Positive**: Standalone embedded SQLite usage, fast in-memory tests, and zero-database-ops server deployments are fully preserved without maintaining a dual SQLite/PostgreSQL backend.
- **Positive**: Single-process SQLite ownership eliminates multi-user WAL permission bugs and cross-process `SQLITE_BUSY` contention between concurrent cache updates and one-off imports.
- **Positive**: Validation agents and read-only apps operate with zero write privileges and zero upstream API credentials while freely iterating on local Git branches of `series.json`.
- **Positive**: Exposing cache updates over an authenticated endpoint keeps `marketfeed-server` simple and scheduler-agnostic while supporting both scheduled jobs (e.g., `systemd` timers or `cron`) and authorized on-demand updates.
- **Positive**: Sharing pure `serde` wire DTOs via `marketfeed-cache` guarantees compile-time protocol alignment between `marketfeed-client` and `marketfeed-server` across lockstep workspace releases while keeping `marketfeed-server` completely decoupled from `marketfeed-client` and `marketfeed-cache` free of HTTP transport dependencies.
- **Trade-off**: Adds one additional workspace crate (`marketfeed-client`) to lockstep release and CI management, and requires maintaining an HTTP API boundary rather than delegating multi-machine access directly to a networked RDBMS.
- **Trade-off**: Because `marketfeed-client` depends on `marketfeed-cache` for shared models and traits, remote-only Rust binaries transitively compile `rusqlite` unless SQLite storage is later gated behind an optional Cargo feature in `marketfeed-cache`.
- **Trade-off**: Remote write operations (large historical imports and update triggers) traverse HTTP and require configuring a write bearer token on authorized machines.
