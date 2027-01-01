# marketfeed

[![CI](https://github.com/drmartinwimmer/marketfeed/actions/workflows/ci.yml/badge.svg)](https://github.com/drmartinwimmer/marketfeed/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/marketfeed.svg)](https://crates.io/crates/marketfeed)
[![Docs.rs](https://docs.rs/marketfeed/badge.svg)](https://docs.rs/marketfeed)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://opensource.org/licenses/MIT)
[![MSRV: 1.89+](https://img.shields.io/badge/MSRV-1.89%2B-blue.svg?logo=rust)](https://www.rust-lang.org/)

Multi-crate Rust workspace for querying, caching, archiving, composing, and validating financial market and currency data.

## Workspace Crates

| Crate                                             | Status | Description                                                                                                                                   |
| ------------------------------------------------- | ------ | --------------------------------------------------------------------------------------------------------------------------------------------- |
| [`marketfeed`](./crates/marketfeed)               | Active | Stateless, lossless Rust client library for financial market APIs and exchange CSV exports                                                    |
| [`marketfeed-cache`](./crates/marketfeed-cache)   | Active | SQLite-backed bitemporal historical archive, demand-driven caching, configurable throttling/quotas, and generic import APIs                   |
| [`marketfeed-series`](./crates/marketfeed-series) | Active | Composed time-series construction, adjustments, FX conversion, declarative data-quality workarounds, and pure validation                      |
| [`marketfeed-cli`](./crates/marketfeed-cli)       | Active | Command-line tool (`marketfeed`) for the `marketfeed*` crates: live queries, CSV parsing, cache management, series queries, and validation    |
| [`marketfeed-client`](./crates/marketfeed-client) | Active | Synchronous HTTP client (`RemoteCache`) implementing `marketfeed-cache` traits for CLI and downstream Rust apps targeting `marketfeed-server` |
| [`marketfeed-server`](./crates/marketfeed-server) | Active | Cache-only HTTP server owning SQLite as the multi-machine concurrency boundary (read-only queries, authenticated writes and cache updates)    |

## Architecture & Specifications

- Workspace specification: [`SPEC.md`](./SPEC.md)
- Workspace design decisions: [`decisions/`](./decisions/)
- Core client crate specification: [`crates/marketfeed/SPEC.md`](./crates/marketfeed/SPEC.md)
- Cache crate specification: [`crates/marketfeed-cache/SPEC.md`](./crates/marketfeed-cache/SPEC.md)
- Client crate specification: [`crates/marketfeed-client/SPEC.md`](./crates/marketfeed-client/SPEC.md)
- Series crate specification: [`crates/marketfeed-series/SPEC.md`](./crates/marketfeed-series/SPEC.md)
- CLI crate specification: [`crates/marketfeed-cli/SPEC.md`](./crates/marketfeed-cli/SPEC.md)
- Server crate specification: [`crates/marketfeed-server/SPEC.md`](./crates/marketfeed-server/SPEC.md)

## Quick Start (`marketfeed`)

### Library

```toml
[dependencies]
marketfeed = "0.2"
```

### CLI

```bash
cargo install marketfeed-cli
```

### Nix / NixOS

The repository flake exposes `packages.<system>.marketfeed`, `packages.<system>.marketfeed-server`, `overlays.default`, and `nixosModules.marketfeed-server` (`nixosModules.default`). See [`crates/marketfeed-server/README.md`](./crates/marketfeed-server/README.md) for a NixOS service configuration example.

See [`crates/marketfeed/README.md`](./crates/marketfeed/README.md) and [`crates/marketfeed-cli/README.md`](./crates/marketfeed-cli/README.md) for full provider documentation, library examples, and CLI usage.

## License

MIT
