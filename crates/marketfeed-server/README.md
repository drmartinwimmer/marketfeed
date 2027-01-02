# marketfeed-server

[![CI](https://github.com/drmartinwimmer/marketfeed/actions/workflows/ci.yml/badge.svg)](https://github.com/drmartinwimmer/marketfeed/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://opensource.org/licenses/MIT)
[![MSRV: 1.89+](https://img.shields.io/badge/MSRV-1.89%2B-blue.svg?logo=rust)](https://www.rust-lang.org/)

Standalone cache-only HTTP server owning SQLite as the single concurrency and access-control boundary for multi-machine `marketfeed` deployments.

## Capabilities

- Single-owner SQLite archive serving single-key queries, multi-provider batched queries (`POST /v1/cache/batch`), and bitemporal audit histories.
- Fail-closed split auth: unauthenticated read-only endpoints alongside constant-time bearer-token authenticated imports (`POST /v1/import/*`) and cache update triggers (`POST /v1/update/*`).
- Request-driven upstream updates compatible with external schedulers (such as `systemd` timers or `cron`) as well as authorized ad-hoc triggers.
- Structured `tracing` request and error logging controlled via `RUST_LOG` (defaulting to `info`), plus graceful shutdown on `SIGINT`/`SIGTERM`.

## Usage

```bash
# Run read-only on loopback (writes disabled when no token file is provided)
marketfeed-server --bind 127.0.0.1:18742

# Enable authenticated imports and cache updates
marketfeed-server --bind 0.0.0.0:18742 --write-token-file /run/secrets/marketfeed-write-token
```

## Specification

- Crate specification: [`SPEC.md`](./SPEC.md)
- Crate design decisions: [`decisions/`](./decisions/)
- Workspace specification: [`../../SPEC.md`](../../SPEC.md)

## License

MIT
